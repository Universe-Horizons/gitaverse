// Builds the "Universe" view of a repository from the core's DTOs: one horizontal lane per
// branch, commits placed in time order, working-copy files and stashes. Pure, no I/O.
import type { CommitSummaryDto, RefDto, RefsViewDto, StatusDto } from '@git-averse/api';

import type {
  LocalBranch,
  RemoteBranches,
  RepoOperation,
  RepoSnapshot,
} from '../../shared/bridge.js';
import type {
  Author,
  BranchRef,
  Commit,
  FileStatus,
  Lane,
  Stash,
  WipFile,
} from '../../src/model/types.js';

/** Lane colours (from the design), used in order. */
export const LANE_COLORS = [
  '#56B4E9',
  '#2BB589',
  '#E8743B',
  '#CC79A7',
  '#7FA7FF',
  '#E69F00',
  '#B9A6FF',
  '#6FD3C1',
  '#F29CB5',
  '#F6B48C',
  '#8FB8FF',
  '#C9D86B',
] as const;
const MERGED_COLOR = '#7C8597';
const AUTHOR_COLORS = ['#B9A6FF', '#6FD3C1', '#F6B48C', '#8FB8FF', '#F29CB5', '#C9D86B', '#F2B84B'];

/** Most lanes a branch kind may take; the rest show as pills on their tip. */
export const MAX_LOCAL_LANES = 16;
export const MAX_REMOTE_LANES = 8;
export const MAX_MERGED_ROWS = 4;

const PRIMARY = ['main', 'master', 'trunk', 'develop', 'dev'];

export interface LayoutInput {
  readonly repoId: string;
  readonly path: string;
  /** Newest first, as `git log --date-order` returns them. */
  readonly commits: readonly CommitSummaryDto[];
  readonly complete: boolean;
  readonly refs: RefsViewDto;
  readonly status: StatusDto;
  readonly journal?: RepoSnapshot['journal'];
}

/** A branch keeps its colour whatever is checked out: trunk colours are fixed, others hashed. */
export function laneColor(name: string): string {
  const short = name.replace(/^[^/]+\/(?=(main|master|trunk|develop|dev)$)/, '');
  if (short === 'main' || short === 'master' || short === 'trunk') return LANE_COLORS[0];
  if (short === 'develop' || short === 'dev') return LANE_COLORS[1];
  return LANE_COLORS[2 + (hash(name) % (LANE_COLORS.length - 2))] ?? LANE_COLORS[2];
}

function hash(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

/** "Ana Ruiz" → "AR"; "kenji" → "KE". */
export function initialsOf(name: string): string {
  const parts = name
    .trim()
    .split(/[\s._-]+/)
    .filter(Boolean);
  if (parts.length >= 2)
    return ((parts[0]?.[0] ?? '') + (parts[parts.length - 1]?.[0] ?? '')).toUpperCase();
  return (parts[0] ?? '?').slice(0, 2).toUpperCase();
}

/** Author key: the lower-cased e-mail (stable across name spellings). */
export function authorKey(email: string, name: string): string {
  return (email || name).toLowerCase();
}

export function makeAuthor(name: string, email: string): Author {
  return {
    name: name || email,
    color: AUTHOR_COLORS[hash(email.toLowerCase()) % AUTHOR_COLORS.length] ?? '#B9A6FF',
    initials: initialsOf(name || email),
  };
}

/** `refs/heads/feature/x` → `feature/x`; `refs/remotes/origin/main` → `origin/main`. */
export function shortRef(name: string): string {
  return name.replace(/^refs\/(heads|remotes|tags)\//, '');
}

function targetOf(r: RefDto): string {
  return r.peeled ?? r.oid;
}

/** Status letter shown on the file badge. */
function badge(code: string): FileStatus {
  switch (code) {
    case 'A':
    case '?':
      return 'A';
    case 'D':
      return 'D';
    case 'R':
      return 'R';
    case 'U':
      return 'C';
    default:
      return 'M';
  }
}

/** Working-copy files: staged (`s`), unstaged (`u`) or both (`partial`). Ignored files are skipped. */
export function wipFiles(status: StatusDto): WipFile[] {
  const out: WipFile[] = [];
  for (const e of status.entries) {
    if (e.index === '!' || e.worktree === '!') continue;
    if (e.conflict !== undefined || e.index === 'U' || e.worktree === 'U') {
      out.push({ p: e.path, s: 'C', st: 'u' });
      continue;
    }
    const untracked = e.index === '?' || e.worktree === '?';
    const staged = !untracked && e.index !== '.';
    const unstaged = untracked || e.worktree !== '.';
    const st = staged && unstaged ? 'partial' : staged ? 's' : 'u';
    out.push({ p: e.path, s: badge(unstaged ? (untracked ? '?' : e.worktree) : e.index), st });
  }
  return out;
}

export function conflictedPaths(status: StatusDto): string[] {
  return status.entries
    .filter((e) => e.conflict !== undefined || e.index === 'U' || e.worktree === 'U')
    .map((e) => e.path);
}

export function operationOf(status: StatusDto): RepoOperation {
  const o = status.operation;
  switch (o.kind) {
    case 'rebase':
      return {
        kind: 'rebase',
        ...(o.current === undefined ? {} : { current: o.current }),
        ...(o.total === undefined ? {} : { total: o.total }),
        ...(o.onto === undefined ? {} : { onto: o.onto }),
      };
    case 'none':
    case 'merge':
    case 'cherryPick':
    case 'revert':
    case 'bisect':
      return { kind: o.kind };
  }
}

interface LaneSeed {
  readonly name: string;
  readonly ref: string | null;
  readonly kind: NonNullable<Lane['kind']>;
  readonly tip: string;
  readonly upstreamRef?: string;
  readonly ahead: number;
  readonly behind: number;
  readonly up: string | null;
}

function primaryRank(name: string): number {
  const i = PRIMARY.indexOf(name);
  return i < 0 ? PRIMARY.length : i;
}

/** Builds the snapshot. Commits with a parent outside the loaded window keep that parent id. */
export function buildSnapshot(input: LayoutInput): RepoSnapshot {
  const { refs, status } = input;
  // `git log --all` also walks refs/stash: a stash's own commits (and its index and untracked
  // commits) are not history; stashes show as markers on their base commit instead.
  const stashOids = new Set(
    refs.stashes.flatMap((s) => [
      s.oid,
      s.indexOid,
      ...(s.untrackedOid === undefined ? [] : [s.untrackedOid]),
    ]),
  );
  const summaries = input.commits.filter((c) => !stashOids.has(c.oid));
  const byId = new Map<string, CommitSummaryDto>();
  for (const c of summaries) byId.set(c.oid, c);
  // Oldest first: date order lists children before parents, so reversing gives a valid timeline.
  const ordered = [...summaries].reverse();
  const colOf = new Map<string, number>();
  ordered.forEach((c, i) => colOf.set(c.oid, i));
  const tipTime = (oid: string): number => byId.get(oid)?.author.time ?? 0;

  // ---- lane seeds: HEAD (or detached), primary branches, other local, remote-only
  // An unborn branch (no commits yet) still has a name.
  const headRef = refs.head.kind === 'detached' ? undefined : refs.head.ref;
  const localSeeds: LaneSeed[] = refs.local.map((r) => ({
    name: shortRef(r.name),
    ref: r.name,
    kind: 'local',
    tip: targetOf(r),
    ...(r.upstream === undefined ? {} : { upstreamRef: r.upstream }),
    ahead: r.track?.ahead ?? 0,
    behind: r.track?.behind ?? 0,
    up: r.upstream === undefined ? null : shortRef(r.upstream),
  }));
  // Primary branches claim first, so the trunk keeps its history whatever is checked out;
  // then the checked-out branch, then the rest by recency.
  localSeeds.sort((a, b) => {
    const pa = primaryRank(a.name);
    const pb = primaryRank(b.name);
    if (pa !== pb) return pa - pb;
    const ha = a.ref === headRef ? 0 : 1;
    const hb = b.ref === headRef ? 0 : 1;
    if (ha !== hb) return ha - hb;
    return tipTime(b.tip) - tipTime(a.tip);
  });
  const tracked = new Set(
    localSeeds.flatMap((s) => (s.upstreamRef === undefined ? [] : [s.upstreamRef])),
  );
  const remoteSeeds: LaneSeed[] = refs.remotes
    .flatMap((g) => g.refs)
    .filter((r) => !r.name.endsWith('/HEAD') && !tracked.has(r.name))
    .map((r) => ({
      name: shortRef(r.name),
      ref: r.name,
      kind: 'remote' as const,
      tip: targetOf(r),
      ahead: 0,
      behind: 0,
      up: null,
    }))
    .sort((a, b) => tipTime(b.tip) - tipTime(a.tip));

  const primaries = localSeeds.filter((s) => primaryRank(s.name) < PRIMARY.length);
  const seeds: LaneSeed[] = [...primaries];
  if (refs.head.kind === 'detached' && refs.head.oid !== undefined) {
    seeds.push({
      name: `HEAD (${refs.head.oid.slice(0, 7)})`,
      ref: null,
      kind: 'detached',
      tip: refs.head.oid,
      ahead: 0,
      behind: 0,
      up: null,
    });
  }
  seeds.push(...localSeeds.filter((s) => primaryRank(s.name) >= PRIMARY.length));
  seeds.push(...remoteSeeds);

  // ---- claim first-parent chains
  const laneOf = new Map<string, number>();
  const lanes: Lane[] = [];
  const pills: BranchRef[] = [];
  let localCount = 0;
  let remoteCount = 0;
  const claim = (tip: string, lane: number): number => {
    let n = 0;
    let cur: string | undefined = tip;
    while (cur !== undefined && byId.has(cur) && !laneOf.has(cur)) {
      laneOf.set(cur, lane);
      n++;
      cur = byId.get(cur)?.parents[0];
    }
    return n;
  };
  for (const seed of seeds) {
    const isHeadLane = seed.kind === 'detached' || (seed.ref !== null && seed.ref === headRef);
    const budgetLeft =
      seed.kind === 'remote' ? remoteCount < MAX_REMOTE_LANES : localCount < MAX_LOCAL_LANES;
    const ownsTip = byId.has(seed.tip) && !laneOf.has(seed.tip);
    if (!isHeadLane && (!budgetLeft || !ownsTip)) {
      if (byId.has(seed.tip)) pills.push({ name: seed.name, at: seed.tip });
      continue;
    }
    const index = lanes.length;
    claim(seed.tip, index);
    if (seed.kind === 'remote') remoteCount++;
    else localCount++;
    const upstreamTip =
      seed.upstreamRef === undefined
        ? undefined
        : refs.remotes.flatMap((g) => g.refs).find((r) => r.name === seed.upstreamRef);
    const remoteOid = upstreamTip !== undefined ? targetOf(upstreamTip) : null;
    lanes.push({
      name: seed.name,
      color: laneColor(seed.name),
      up: seed.up,
      remote: remoteOid !== null && byId.has(remoteOid) ? remoteOid : null,
      ahead: seed.ahead,
      behind: seed.behind,
      kind: seed.kind,
      ...(seed.ref === null ? {} : { ref: seed.ref }),
    });
  }
  // The checked-out branch always has a lane (it carries the working-changes node).
  let head = lanes.findIndex(
    (l) => l.kind === 'detached' || (headRef !== undefined && l.ref === headRef),
  );
  if (head < 0) {
    head = lanes.length;
    const name = headRef !== undefined ? shortRef(headRef) : 'HEAD';
    lanes.push({
      name,
      color: laneColor(name),
      up: null,
      remote: null,
      ahead: 0,
      behind: 0,
      kind: 'local',
      ...(headRef === undefined ? {} : { ref: headRef }),
    });
  }

  // ---- commits no branch reaches by first parents (merged and deleted branches): packed rows
  const children = new Map<string, number>();
  for (const c of ordered) {
    const col = colOf.get(c.oid) ?? 0;
    for (const p of c.parents) children.set(p, Math.max(children.get(p) ?? -1, col));
  }
  const chains: { tip: string; start: number; end: number }[] = [];
  for (const c of summaries) {
    if (laneOf.has(c.oid)) continue;
    // Walk this chain without claiming yet, to know its extent.
    let cur: string | undefined = c.oid;
    let start = colOf.get(c.oid) ?? 0;
    const members: string[] = [];
    while (cur !== undefined && byId.has(cur) && !laneOf.has(cur) && !members.includes(cur)) {
      members.push(cur);
      start = Math.min(start, colOf.get(cur) ?? start);
      cur = byId.get(cur)?.parents[0];
    }
    for (const m of members) laneOf.set(m, -1);
    const end = Math.max(colOf.get(c.oid) ?? 0, children.get(c.oid) ?? -1);
    chains.push({ tip: c.oid, start, end });
  }
  if (chains.length) {
    chains.sort((a, b) => a.start - b.start);
    const rowEnds: number[] = [];
    const rowLane: number[] = [];
    for (const ch of chains) {
      let row = rowEnds.findIndex((end) => end < ch.start);
      if (row < 0) {
        if (rowEnds.length < MAX_MERGED_ROWS) {
          row = rowEnds.length;
          rowEnds.push(-1);
          rowLane.push(lanes.length);
          lanes.push({
            name: rowEnds.length === 1 ? 'merged branches' : `merged branches ${rowEnds.length}`,
            color: MERGED_COLOR,
            up: null,
            remote: null,
            ahead: 0,
            behind: 0,
            kind: 'merged',
          });
        } else {
          // All rows busy: the row that frees up first takes it (overlap is drawn, nothing is lost).
          row = rowEnds.indexOf(Math.min(...rowEnds));
        }
      }
      rowEnds[row] = Math.max(rowEnds[row] ?? -1, ch.end);
      // Claim for real now: reset the provisional marks of this chain.
      let cur: string | undefined = ch.tip;
      while (cur !== undefined && laneOf.get(cur) === -1) {
        laneOf.set(cur, rowLane[row] ?? 0);
        cur = byId.get(cur)?.parents[0];
      }
    }
  }

  // ---- display order: primary branches first, HEAD next, then the rest; merged rows last
  const order = lanes
    .map((l, i) => ({ l, i }))
    .sort((a, b) => {
      const ka = a.l.kind === 'merged' ? 3 : a.l.kind === 'remote' ? 2 : 1;
      const kb = b.l.kind === 'merged' ? 3 : b.l.kind === 'remote' ? 2 : 1;
      if (ka !== kb) return ka - kb;
      const pa = primaryRank(a.l.name);
      const pb = primaryRank(b.l.name);
      if (pa !== pb) return pa - pb;
      if (a.i === head) return -1;
      if (b.i === head) return 1;
      return a.i - b.i;
    });
  const remap = new Map<number, number>();
  order.forEach((o, k) => remap.set(o.i, k));
  const sortedLanes = order.map((o) => o.l);

  // ---- authors, tags, commits
  const authors: Record<string, Author> = {};
  const tagsAt = new Map<string, string[]>();
  const tags: BranchRef[] = [];
  for (const t of refs.tags) {
    const at = targetOf(t);
    const name = shortRef(t.name);
    tags.push({ name, at });
    tagsAt.set(at, [...(tagsAt.get(at) ?? []), name]);
  }
  const commits: Commit[] = ordered.map((c) => {
    const key = authorKey(c.author.email, c.author.name);
    authors[key] ??= makeAuthor(c.author.name, c.author.email);
    return {
      id: c.oid,
      lane: remap.get(laneOf.get(c.oid) ?? head) ?? 0,
      parents: c.parents,
      msg: c.subject,
      author: key,
      col: colOf.get(c.oid) ?? 0,
      ts: c.author.time * 1000,
      tags: tagsAt.get(c.oid) ?? [],
      body: '',
      co: [],
    };
  });

  const stashes: Stash[] = refs.stashes.map((s) => ({
    base: s.baseOid,
    msg: s.message,
    files: [],
  }));
  const remotes: RemoteBranches[] = refs.remotes.map((g) => ({
    remote: g.remote,
    branches: g.refs
      .filter((r) => !r.name.endsWith('/HEAD'))
      .map((r) => ({ name: shortRef(r.name), at: targetOf(r) })),
  }));

  const branches: LocalBranch[] = refs.local
    .map((r) => {
      const idx = lanes.findIndex((l) => l.ref === r.name);
      return {
        name: shortRef(r.name),
        at: targetOf(r),
        current: r.name === headRef,
        upstream: r.upstream === undefined ? null : shortRef(r.upstream),
        ahead: r.track?.ahead ?? 0,
        behind: r.track?.behind ?? 0,
        lane: idx < 0 ? null : (remap.get(idx) ?? null),
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name));

  const headLane = sortedLanes[remap.get(head) ?? 0];
  const headName =
    refs.head.kind === 'detached'
      ? (refs.head.oid ?? 'HEAD').slice(0, 7)
      : headRef !== undefined
        ? shortRef(headRef)
        : (headLane?.name ?? 'HEAD');
  return {
    repoId: input.repoId,
    path: input.path,
    name: input.path.split(/[\\/]/).filter(Boolean).pop() ?? input.path,
    commits,
    lanes: sortedLanes,
    head: remap.get(head) ?? 0,
    headName,
    headState: refs.head.kind,
    wip: wipFiles(status),
    stashes,
    refs: pills,
    branches,
    tags,
    remotes,
    authors,
    operation: operationOf(status),
    conflicted: conflictedPaths(status),
    journal: input.journal ?? [],
    loaded: commits.length,
    complete: input.complete,
  };
}
