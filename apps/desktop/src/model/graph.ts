// Pure helpers for the "Universe" commit graph: time runs left → right, one horizontal lane per branch.
import { churn, isObjectId, MONTHS } from '../data/demo';

import type { Commit, Lane } from './types';

export type SizeBy = 'lines' | 'files' | 'uniform';
export type Density = 'comfortable' | 'compact';

/** Pixel geometry of the graph at a zoom level. */
export interface GraphGeometry {
  /** Column width. */
  readonly cw: number;
  /** Lane height. */
  readonly lh: number;
  /** Height of the month axis at the top. */
  readonly axis: number;
  /** Left padding before column 0. */
  readonly padLeft: number;
  readonly zoom: number;
}

export const MIN_ZOOM = 0.5;
export const MAX_ZOOM = 3;
const BASE_CW = 96;
export const GRAPH_PAD_LEFT = 48;

export function geometry(zoom: number, density: Density = 'comfortable'): GraphGeometry {
  const base = density === 'compact' ? 104 : 128;
  return {
    cw: BASE_CW * zoom,
    lh: Math.round(base * (0.6 + 0.4 * zoom)),
    axis: 40,
    padLeft: GRAPH_PAD_LEFT,
    zoom,
  };
}

export function clampZoom(z: number): number {
  return Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, z));
}

export function colX(g: GraphGeometry, col: number): number {
  return g.padLeft + col * g.cw;
}

export function maxCol(commits: readonly Commit[]): number {
  let m = -1;
  for (const c of commits) if (c.col > m) m = c.col;
  return m;
}

/** Newest commit of a lane (highest column), or null for an empty lane. */
export function headOf(commits: readonly Commit[], lane: number): Commit | null {
  let h: Commit | null = null;
  for (const c of commits) if (c.lane === lane && (h === null || c.col > h.col)) h = c;
  return h;
}

/** Commits of a lane, oldest first. */
export function laneCommits(commits: readonly Commit[], lane: number): Commit[] {
  return commits.filter((c) => c.lane === lane).sort((a, b) => a.col - b.col);
}

export function isMerge(c: Commit): boolean {
  return c.parents.length > 1;
}

/** Star diameter in pixels: scaled by churn, files, or uniform. Merges are small. */
/** False for a real commit whose size is still loading. */
export function churnKnown(c: Commit): boolean {
  return c.churn !== undefined || !isObjectId(c.id);
}

/** Largest star, in pixels at 100 % zoom: about a third of a column, so neighbours never touch. */
export const MAX_STAR = 32;

/**
 * Star diameter in pixels. Size grows with the logarithm of lines (or files) changed, so a
 * 10,000-line commit is noticeably bigger than a 10-line one without swallowing its neighbours.
 */
export function nodeSize(c: Commit, sizeBy: SizeBy, zoom: number): number {
  if (isMerge(c)) return Math.round(10 * zoom);
  if (sizeBy === 'uniform') return Math.round(16 * zoom);
  if (!churnKnown(c)) return Math.round(12 * zoom);
  const ch = churn(c);
  const v =
    sizeBy === 'files'
      ? 9 + 7 * Math.log2(1 + ch.files)
      : 9 + 5.5 * Math.log10(1 + ch.add + ch.del);
  return Math.round(Math.min(MAX_STAR, Math.max(9, v)) * zoom);
}

/** Stellar class for a commit's size, used in labels and the detail panel. */
export function sizeClass(c: Commit): string {
  if (isMerge(c)) return 'merge';
  if (!churnKnown(c)) return '';
  const ch = churn(c);
  const t = ch.add + ch.del;
  return t > 1000 ? 'supergiant' : t > 250 ? 'giant' : t > 60 ? 'main sequence' : 'dwarf';
}

/** 1234 → "1.2k", 12345 → "12k". */
export function kfmt(n: number): string {
  if (n < 1000) return String(n);
  return (n / 1000).toFixed(n >= 10000 ? 0 : 1).replace(/\.0$/, '') + 'k';
}

export function starBackground(color: string): string {
  return `radial-gradient(circle at 50% 50%, var(--core) 0%, ${color} 24%, ${color}AA 42%, ${color}33 60%, transparent 71%)`;
}

/** Lanes shown in the graph, in order, given hide/solo/focus-HEAD settings. */
export function visibleLanes(
  laneCount: number,
  opts: {
    readonly hidden: Readonly<Record<number, boolean>>;
    readonly solo: number | null;
    readonly smart: boolean;
    readonly head: number;
  },
): number[] {
  const all = Array.from({ length: laneCount }, (_v, i) => i);
  if (opts.smart) return all.filter((i) => i === opts.head || i === 1);
  if (opts.solo !== null) return all.filter((i) => i === opts.solo);
  return all.filter((i) => opts.hidden[i] !== true);
}

/** Ancestors and descendants of a commit (including itself). */
export function lineage(commits: readonly Commit[], id: string): Set<string> {
  const byId = new Map(commits.map((c) => [c.id, c]));
  const out = new Set<string>();
  const stack = [id];
  while (stack.length) {
    const cur = stack.pop();
    if (cur === undefined || out.has(cur)) continue;
    out.add(cur);
    for (const p of byId.get(cur)?.parents ?? []) stack.push(p);
  }
  const kids = new Map<string, string[]>();
  for (const c of commits) {
    for (const p of c.parents) {
      const list = kids.get(p) ?? [];
      list.push(c.id);
      kids.set(p, list);
    }
  }
  const down = [id];
  while (down.length) {
    const cur = down.pop();
    if (cur === undefined) continue;
    for (const k of kids.get(cur) ?? []) {
      if (!out.has(k)) {
        out.add(k);
        down.push(k);
      }
    }
  }
  return out;
}

/**
 * SVG path from a parent to a child. Same lane: straight. First parent on another lane: the
 * child's lane curves out of the parent. Second (merged) parent: curves into the child late.
 */
export function edgePath(
  g: GraphGeometry,
  from: { readonly x: number; readonly y: number },
  to: { readonly x: number; readonly y: number },
  firstParent: boolean,
): string {
  const { x: x1, y: y1 } = from;
  const { x: x2, y: y2 } = to;
  const cw = g.cw;
  if (y1 === y2) return `M${x1} ${y1}L${x2} ${y2}`;
  if (firstParent) {
    const m = Math.min(x2, x1 + cw);
    return `M${x1} ${y1}C${x1 + cw * 0.6} ${y1} ${m - cw * 0.6} ${y2} ${m} ${y2}L${x2} ${y2}`;
  }
  const m = Math.max(x1, x2 - cw);
  return `M${x1} ${y1}L${m} ${y1}C${m + cw * 0.6} ${y1} ${x2 - cw * 0.6} ${y2} ${x2} ${y2}`;
}

export interface MonthTick {
  readonly x: number;
  readonly label: string;
}

/** One tick at the first commit of each calendar month. */
export function monthTicks(g: GraphGeometry, commits: readonly Commit[]): MonthTick[] {
  const ticks: MonthTick[] = [];
  let last = -1;
  for (const c of [...commits].sort((a, b) => a.col - b.col)) {
    const d = new Date(c.ts);
    const m = d.getFullYear() * 12 + d.getMonth();
    if (m !== last) {
      last = m;
      ticks.push({
        x: colX(g, c.col) - g.cw / 2,
        label: `${MONTHS[d.getMonth()] ?? ''} ${d.getFullYear()}`,
      });
    }
  }
  return ticks;
}

/** Remote names ("origin", "upstream") whose tracking ref points at each commit. */
export function remoteMarkers(lanes: readonly Lane[]): Map<string, string[]> {
  const at = new Map<string, string[]>();
  const add = (id: string, name: string): void => {
    const list = at.get(id) ?? [];
    list.push(name);
    at.set(id, list);
  };
  for (const l of lanes) {
    if (l.remote !== null) add(l.remote, 'origin');
    if (l.upstream !== undefined) add(l.upstream, 'upstream');
  }
  return at;
}

/** Ahead/behind summary shown under a lane name. */
export function aheadBehindLabel(l: Lane): string {
  if (l.kind === 'merged') return 'merged, branch deleted';
  if (l.kind === 'remote') return 'remote only';
  if (l.kind === 'detached') return 'detached HEAD';
  return l.up !== null ? `↑${l.ahead} ↓${l.behind}` : `local only · ↑${l.ahead}`;
}

/** Commit search: message substring, SHA prefix or author name substring. */
export function matchesSearch(
  c: Commit,
  query: string,
  shaOf: (id: string) => string,
  authorName: (id: string) => string,
): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return (
    c.msg.toLowerCase().includes(q) ||
    shaOf(c.id).startsWith(q) ||
    authorName(c.author).toLowerCase().includes(q)
  );
}
