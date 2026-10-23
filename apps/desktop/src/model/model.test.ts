import { describe, expect, it } from 'vitest';

import {
  churn,
  diffFor,
  filesFor,
  formatDate,
  hash,
  makeCommits,
  MERGE,
  relativeDate,
  segments,
  sha,
  tokens,
  wordDiff,
  DEMO_NOW,
} from '../data/demo';

import { lineSegments, splitRows, wordHighlights } from './diff';
import { fuzzyFilter, fuzzyScore } from './fuzzy';
import {
  aheadBehindLabel,
  clampZoom,
  colX,
  edgePath,
  geometry,
  headOf,
  kfmt,
  laneCommits,
  lineage,
  matchesSearch,
  MAX_STAR,
  maxCol,
  monthTicks,
  nodeSize,
  remoteMarkers,
  sizeClass,
  visibleLanes,
} from './graph';
import { isConflict, mergeOutput, NO_CHOICES, takeAll, unresolvedCount } from './merge';
import { moveItem, planRebase, replayLane, type TodoItem } from './rebase';

import type { Commit, DiffLine, Lane } from './types';

const commits = makeCommits();
const byId = (id: string): Commit => {
  const c = commits.find((x) => x.id === id);
  if (!c) throw new Error(`no commit ${id}`);
  return c;
};

describe('demo data helpers', () => {
  it('hash is FNV-1a and stable', () => {
    expect(hash('')).toBe(2166136261);
    expect(hash('c1')).toBe(hash('c1'));
    expect(hash('c1')).not.toBe(hash('c2'));
  });

  it('sha is deterministic hex of the requested length', () => {
    expect(sha('c24')).toMatch(/^[0-9a-f]{7}$/);
    expect(sha('c24', 40)).toMatch(/^[0-9a-f]{40}$/);
    expect(sha('c24', 40).startsWith(sha('c24'))).toBe(true);
    expect(sha('c24')).not.toBe(sha('c23'));
  });

  it('formats dates and relative times', () => {
    expect(formatDate(new Date(2026, 8, 12, 3, 6).getTime())).toBe('Sep 12, 2026 · 03:06');
    expect(relativeDate(DEMO_NOW)).toBe('just now');
    expect(relativeDate(DEMO_NOW - 864e5)).toBe('yesterday');
    expect(relativeDate(DEMO_NOW - 5 * 864e5)).toBe('5 days ago');
    expect(relativeDate(DEMO_NOW - 31 * 864e5)).toBe('1 month ago');
    expect(relativeDate(DEMO_NOW - 95 * 864e5)).toBe('3 months ago');
  });

  it('builds 27 commits in column order with tags, bodies and co-authors', () => {
    expect(commits).toHaveLength(27);
    expect(commits.map((c) => c.col)).toEqual(commits.map((_c, i) => i));
    expect(byId('c12').tags).toEqual(['v0.2.0']);
    expect(byId('c22').co).toEqual(['PN']);
    expect(byId('c14').body).toContain('Keychain');
    expect(byId('c6').parents).toEqual(['c4', 'c5']);
  });

  it('picks 1–3 files from the lane pool, or returns explicit files', () => {
    for (const c of commits) {
      const fs = filesFor(c);
      expect(fs.length).toBeGreaterThanOrEqual(1);
      expect(fs.length).toBeLessThanOrEqual(3);
    }
    const explicit = { ...byId('c1'), files: [{ p: 'x.ts', s: 'A' as const }] };
    expect(filesFor(explicit)).toEqual([{ p: 'x.ts', s: 'A' }]);
  });

  it('reports churn: fixed values, merges zero, explicit files scaled', () => {
    expect(churn(byId('c24'))).toMatchObject({ add: 1900, del: 1650 });
    expect(churn(byId('c12'))).toEqual({ add: 0, del: 0, files: 0 });
    const explicit = {
      ...byId('c3'),
      files: [
        { p: 'a', s: 'M' as const },
        { p: 'b', s: 'M' as const },
      ],
    };
    expect(churn(explicit)).toEqual({ add: 76, del: 22, files: 2 });
    const generic = churn(byId('c3'));
    expect(generic.add).toBeGreaterThanOrEqual(6);
    expect(generic.del).toBeLessThanOrEqual(generic.add);
  });

  it('produces diffs by status', () => {
    expect(diffFor('src/a.test.ts', 'A')[0]?.lines.every((l) => l[0] === '+')).toBe(true);
    expect(diffFor('src/old.ts', 'D')[0]?.lines.every((l) => l[0] === '-')).toBe(true);
    const m = diffFor('src/palette/rank.ts', 'M');
    expect(m).toHaveLength(2);
    expect(m[0]?.h).toContain('export function rank');
    expect(diffFor('src/diff/eol-utils.ts', 'M')[0]?.h).toContain('eolUtils');
  });

  it('tokenizes keywords, strings and comments', () => {
    const t = tokens("import x from 'y'; // hi", 'base');
    expect(t.find((x) => x.t === 'import')?.c).toBe('var(--kw)');
    expect(t.find((x) => x.t === "'y'")?.c).toBe('var(--str)');
    expect(t.find((x) => x.t === '// hi')?.c).toBe('var(--faint)');
    expect(t.map((x) => x.t).join('')).toBe("import x from 'y'; // hi");
  });

  it('highlights a range inside a line', () => {
    const segs = segments('abcdef', 2, 4, 'HL');
    expect(segs.map((s) => s.t).join('')).toBe('abcdef');
    expect(segs.find((s) => s.bg === 'HL')?.t).toBe('cd');
    expect(segments('abc', null, null, 'HL').every((s) => s.bg === 'transparent')).toBe(true);
  });

  it('wordDiff trims the common prefix and suffix', () => {
    expect(wordDiff('threshold: 0.2,', 'threshold: 0.35,')).toEqual([
      [13, 14],
      [13, 15],
    ]);
    expect(wordDiff('same', 'same')).toEqual([
      [4, 4],
      [4, 4],
    ]);
  });
});

describe('graph', () => {
  it('computes geometry and clamps zoom', () => {
    const g = geometry(1);
    expect(g.cw).toBe(96);
    expect(g.lh).toBe(128);
    expect(geometry(1, 'compact').lh).toBe(104);
    expect(geometry(2).lh).toBe(Math.round(128 * 1.4));
    expect(colX(g, 2)).toBe(48 + 192);
    expect(clampZoom(10)).toBe(3);
    expect(clampZoom(0.1)).toBe(0.5);
  });

  it('finds lane heads and lane commits', () => {
    expect(maxCol(commits)).toBe(26);
    expect(maxCol([])).toBe(-1);
    expect(headOf(commits, 2)?.id).toBe('c22');
    expect(headOf(commits, 99)).toBeNull();
    expect(laneCommits(commits, 5).map((c) => c.id)).toEqual(['c15', 'c21', 'c26']);
  });

  it('sizes stars by the logarithm of lines or files, capped so neighbours never touch', () => {
    expect(nodeSize(byId('c12'), 'lines', 1)).toBe(10);
    // c24 changes 3,550 lines: big, but capped well below a 96 px column.
    expect(nodeSize(byId('c24'), 'lines', 1)).toBe(Math.round(9 + 5.5 * Math.log10(3551)));
    expect(nodeSize(byId('c24'), 'lines', 1)).toBeLessThanOrEqual(MAX_STAR);
    expect(nodeSize(byId('c26'), 'lines', 1)).toBeLessThan(nodeSize(byId('c24'), 'lines', 1));
    expect(nodeSize(byId('c3'), 'uniform', 2)).toBe(32);
    const files = filesFor(byId('c3')).length;
    expect(nodeSize(byId('c3'), 'files', 1)).toBe(Math.round(9 + 7 * Math.log2(1 + files)));
    for (const c of commits) {
      for (const by of ['lines', 'files', 'uniform'] as const) {
        expect(nodeSize(c, by, 1)).toBeLessThanOrEqual(MAX_STAR);
        expect(nodeSize(c, by, 1)).toBeGreaterThanOrEqual(9);
      }
    }
  });

  it('real commits whose size is still loading get a neutral small star', () => {
    const real = { ...byId('c3'), id: 'a'.repeat(40) };
    expect(nodeSize(real, 'lines', 1)).toBe(12);
    expect(nodeSize({ ...real, churn: { add: 1000, del: 0, files: 3 } }, 'lines', 1)).toBe(
      Math.round(9 + 5.5 * Math.log10(1001)),
    );
  });

  it('classifies stars by churn', () => {
    expect(sizeClass(byId('c12'))).toBe('merge');
    expect(sizeClass(byId('c24'))).toBe('supergiant');
    expect(sizeClass(byId('c8'))).toBe('giant');
    expect(sizeClass(byId('c26'))).toBe('main sequence');
  });

  it('formats thousands', () => {
    expect(kfmt(999)).toBe('999');
    expect(kfmt(1000)).toBe('1k');
    expect(kfmt(1650)).toBe('1.6k');
    expect(kfmt(12345)).toBe('12k');
  });

  it('chooses visible lanes', () => {
    const base = { hidden: {}, solo: null, smart: false, head: 2 };
    expect(visibleLanes(6, base)).toEqual([0, 1, 2, 3, 4, 5]);
    expect(visibleLanes(6, { ...base, hidden: { 3: true } })).toEqual([0, 1, 2, 4, 5]);
    expect(visibleLanes(6, { ...base, solo: 4 })).toEqual([4]);
    expect(visibleLanes(6, { ...base, smart: true, solo: 4 })).toEqual([1, 2]);
  });

  it('collects ancestors and descendants', () => {
    const l = lineage(commits, 'c6');
    expect(l.has('c0')).toBe(true);
    expect(l.has('c5')).toBe(true);
    expect(l.has('c22')).toBe(true);
    expect(l.has('c13')).toBe(true);
    // c7 (minimap) branches off c6 but is neither an ancestor nor a descendant of c9 (oauth).
    const oauth = lineage(commits, 'c9');
    expect(oauth.has('c25')).toBe(true);
    expect(oauth.has('c5')).toBe(true);
    expect(oauth.has('c7')).toBe(false);
  });

  it('draws straight, fork and merge edges', () => {
    const g = geometry(1);
    expect(edgePath(g, { x: 0, y: 10 }, { x: 96, y: 10 }, true)).toBe('M0 10L96 10');
    expect(edgePath(g, { x: 0, y: 10 }, { x: 300, y: 50 }, true)).toMatch(
      /^M0 10C.* 96 50L300 50$/,
    );
    expect(edgePath(g, { x: 0, y: 10 }, { x: 300, y: 50 }, false)).toMatch(/^M0 10L204 10C/);
  });

  it('places one tick per month', () => {
    const ticks = monthTicks(geometry(1), commits);
    expect(ticks[0]?.label).toBe('Apr 2026');
    expect(new Set(ticks.map((t) => t.label)).size).toBe(ticks.length);
  });

  it('marks remote-tracking commits', () => {
    const lanes: Lane[] = [
      { name: 'a', color: '', up: 'origin/a', remote: 'c1', upstream: 'c1', ahead: 0, behind: 0 },
      { name: 'b', color: '', up: null, remote: null, ahead: 2, behind: 0 },
    ];
    expect(remoteMarkers(lanes).get('c1')).toEqual(['origin', 'upstream']);
    expect(aheadBehindLabel(lanes[0]!)).toBe('↑0 ↓0');
    expect(aheadBehindLabel(lanes[1]!)).toBe('local only · ↑2');
    const base = lanes[1]!;
    expect(aheadBehindLabel({ ...base, kind: 'merged' })).toBe('merged, branch deleted');
    expect(aheadBehindLabel({ ...base, kind: 'remote' })).toBe('remote only');
    expect(aheadBehindLabel({ ...base, kind: 'detached' })).toBe('detached HEAD');
  });

  it('matches commit search by message, sha prefix and author', () => {
    const c = byId('c24');
    const name = (): string => 'Lena Fischer';
    expect(matchesSearch(c, '', sha, name)).toBe(true);
    expect(matchesSearch(c, 'ELECTRON', sha, name)).toBe(true);
    expect(matchesSearch(c, sha('c24').slice(0, 4), sha, name)).toBe(true);
    expect(matchesSearch(c, 'lena', sha, name)).toBe(true);
    expect(matchesSearch(c, 'oauth', sha, name)).toBe(false);
  });
});

describe('fuzzy', () => {
  it('scores subsequences with consecutive and word-start bonuses', () => {
    expect(fuzzyScore('Push', '')).toBe(0);
    expect(fuzzyScore('Push', 'xyz')).toBeNull();
    expect(fuzzyScore('Push', 'push')).toBeGreaterThan(fuzzyScore('Pop latest stash', 'ps') ?? 0);
    expect(fuzzyScore('git push', 'g p')).toBe(fuzzyScore('git push', 'gp'));
    expect(fuzzyScore('feature/oauth', 'o')).toBe(3);
  });

  it('filters, ranks and limits', () => {
    const items = ['Fetch all remotes', 'Pull', 'Push', 'Pop latest stash'];
    expect(fuzzyFilter(items, '', (x) => x)).toEqual(items);
    expect(fuzzyFilter(items, 'pu', (x) => x).slice(0, 2)).toEqual(['Pull', 'Push']);
    expect(fuzzyFilter(items, 'zz', (x) => x)).toEqual([]);
    expect(fuzzyFilter(items, '', (x) => x, 2)).toHaveLength(2);
  });
});

describe('rebase planning', () => {
  const todo: TodoItem[] = [
    { id: 'a', action: 'pick', msg: 'A' },
    { id: 'b', action: 'squash', msg: 'B' },
    { id: 'c', action: 'fixup', msg: 'C' },
    { id: 'd', action: 'drop', msg: 'D' },
    { id: 'e', action: 'reword', msg: 'E2' },
  ];

  it('folds squash/fixup and removes drops', () => {
    expect(planRebase(todo)).toEqual([
      { id: 'a', action: 'pick', msg: 'A + B', n: 3 },
      { id: 'e', action: 'reword', msg: 'E2' },
    ]);
  });

  it('keeps a leading squash as its own commit', () => {
    expect(planRebase([{ id: 'x', action: 'squash', msg: 'X' }])).toEqual([
      { id: 'x', action: 'squash', msg: 'X' },
    ]);
  });

  it('moves items and ignores out-of-range moves', () => {
    expect(moveItem([1, 2, 3], 0, 2)).toEqual([2, 3, 1]);
    expect(moveItem([1, 2, 3], 2, 0)).toEqual([3, 1, 2]);
    expect(moveItem([1, 2, 3], 0, 5)).toEqual([1, 2, 3]);
    expect(moveItem([1, 2, 3], 1, 1)).toEqual([1, 2, 3]);
  });

  it('replays a lane onto another commit at the end of the timeline', () => {
    const lane = laneCommits(commits, 5);
    const out = replayLane(commits, 5, 'c24', lane);
    const moved = laneCommits(out, 5);
    expect(out).toHaveLength(commits.length);
    expect(moved.map((c) => c.id)).toEqual(['c15', 'c21', 'c26']);
    expect(moved[0]?.parents).toEqual(['c24']);
    expect(moved[1]?.parents).toEqual(['c15']);
    expect(moved.map((c) => c.col)).toEqual([27, 28, 29]);
  });
});

describe('diff view-models', () => {
  const lines: DiffLine[] = [
    [' ', 1, 1, 'ctx'],
    ['-', 2, null, 'threshold: 0.2,'],
    ['+', null, 2, 'threshold: 0.35,'],
    ['+', null, 3, 'boostRecent: true,'],
    [' ', 3, 4, 'end'],
  ];

  it('pairs deletions with following additions for word highlights', () => {
    const hl = wordHighlights(lines);
    expect(hl.get(1)).toEqual([13, 14]);
    expect(hl.get(2)).toEqual([13, 15]);
    expect(hl.has(3)).toBe(false);
    expect(hl.has(0)).toBe(false);
  });

  it('builds segments with the highlight colour for the line kind', () => {
    const add = lineSegments(lines[2]!, [13, 15]);
    expect(add.find((s) => s.bg === 'var(--addHl)')?.t).toBe('35');
    const del = lineSegments(lines[1]!, [13, 14]);
    expect(del.find((s) => s.bg === 'var(--delHl)')?.t).toBe('2');
  });

  it('builds split rows', () => {
    expect(splitRows(lines)).toEqual([
      { left: 0, right: 0 },
      { left: 1, right: 2 },
      { left: null, right: 3 },
      { left: 4, right: 4 },
    ]);
    expect(splitRows([['-', 1, null, 'x']])).toEqual([{ left: 0, right: null }]);
  });
});

describe('merge tool', () => {
  it('counts unresolved conflicts', () => {
    expect(MERGE.filter(isConflict)).toHaveLength(2);
    expect(unresolvedCount(MERGE, NO_CHOICES)).toBe(2);
    expect(unresolvedCount(MERGE, takeAll('c'))).toBe(0);
    expect(unresolvedCount(MERGE, { h1: { c: true, i: false }, h2: { c: false, i: false } })).toBe(
      1,
    );
  });

  it('writes conflict markers where nothing was chosen', () => {
    const out = mergeOutput(MERGE, NO_CHOICES, 'main', 'fix');
    expect(out.filter((o) => o.kind === 'marker').map((o) => o.t)).toEqual([
      '<<<<<<< main',
      '=======',
      '>>>>>>> fix',
      '<<<<<<< main',
      '=======',
      '>>>>>>> fix',
    ]);
    expect(out.filter((o) => o.kind === 'conflict').every((o) => o.n === null)).toBe(true);
  });

  it('takes one or both sides and numbers the result', () => {
    const ours = mergeOutput(MERGE, takeAll('c'), 'main', 'fix');
    expect(ours.some((o) => o.kind === 'marker')).toBe(false);
    expect(ours.map((o) => o.n)).toEqual(ours.map((_o, i) => i + 1));
    expect(ours.map((o) => o.t)).toContain('const MAX_LINE = 20_000;');
    const both = mergeOutput(
      MERGE,
      { h1: { c: true, i: true }, h2: { c: false, i: true } },
      'main',
      'fix',
    );
    expect(both.filter((o) => o.kind === 'taken')).toHaveLength(3 + 4 + 2);
  });
});
