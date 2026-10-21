import {
  parseRefName,
  parseRevspec,
  refKind,
  type HeadState,
  type Oid,
  type Ref,
  type RefName,
  type Revspec,
} from '../model/index.js';

import type { GraphQuery } from './types.js';

/**
 * The user's graph filters (F-005 hide, F-006 solo, F-012 smart branch visibility, F-013
 * authors, first-parent view). Plain, serialisable data; persisted per repository by the app.
 */
export interface GraphFilters {
  /** Refs hidden from the graph (display only: the refs themselves are untouched). */
  readonly hidden: readonly RefName[];
  /** When non-empty, only these refs are shown. */
  readonly soloed: readonly RefName[];
  readonly hideRemotes?: boolean;
  readonly hideTags?: boolean;
  /** Hide stash rows (applies to synthetic rows; stashes are never walked as tips). */
  readonly hideStashes?: boolean;
  /** Smart branch visibility: HEAD, its target branch and their upstreams only. */
  readonly smart?: boolean;
  /** Only commits by these authors (patterns passed to the source as `--author`). */
  readonly authors?: readonly string[];
  /** Follow only first parents (`--first-parent`). */
  readonly firstParent?: boolean;
}

/** No filter at all: every branch, remote branch and tag. */
export const noGraphFilters: GraphFilters = Object.freeze({ hidden: [], soloed: [] });

/**
 * Branches tried, in order, as the "target branch" of smart visibility (the branch the current
 * branch is expected to merge into). Git has no such setting, so the conventional default
 * branch names are used.
 */
export const smartTargetCandidates: readonly RefName[] = Object.freeze(
  ['refs/heads/main', 'refs/heads/master', 'refs/heads/trunk', 'refs/heads/develop'].flatMap(
    (s) => {
      const r = parseRefName(s);
      return r.ok ? [r.value] : [];
    },
  ),
);

/** Refs that can be graph tips and carry labels: branches, remote branches and tags. */
function isLabelRef(ref: Ref): boolean {
  const kind = refKind(ref.name);
  return kind === 'branch' || kind === 'remoteBranch' || kind === 'tag';
}

/**
 * A ref-visibility specification (Specification pattern): decides which refs are shown as
 * labels and walked as tips.
 *
 * Rules, in order:
 * 1. Only branches, remote branches and tags qualify (stash, notes and internal namespaces
 *    such as `refs/git-averse/*` never do; `remotes/<x>/HEAD` symbolic refs are skipped).
 * 2. A soloed ref is always visible (an explicit solo overrides every hiding rule).
 * 3. With a non-empty solo list, nothing else is visible.
 * 4. With `smart`, only the smart set is visible: the HEAD branch, the first existing
 *    {@link smartTargetCandidates} branch, and the upstreams of both.
 * 5. Explicitly hidden refs, remote branches under `hideRemotes` and tags under `hideTags` are
 *    not visible.
 */
export interface RefVisibility {
  isVisible(ref: Ref): boolean;
  /** Whether the HEAD commit itself is walked (always, unless a solo list excludes it). */
  readonly includeHead: boolean;
}

/** Specification constructors for {@link RefVisibility}. */
export const RefVisibility = {
  /** Every branch, remote branch and tag is visible. */
  all(): RefVisibility {
    return fromFilters(noGraphFilters, [], { kind: 'unborn' });
  },
  /** The visibility the filters describe, evaluated against the current refs and HEAD. */
  fromFilters(filters: GraphFilters, refs: readonly Ref[], head: HeadState): RefVisibility {
    return fromFilters(filters, refs, head);
  },
} as const;

function isRemoteHead(ref: Ref): boolean {
  return refKind(ref.name) === 'remoteBranch' && ref.name.endsWith('/HEAD');
}

function smartSet(refs: readonly Ref[], head: HeadState): ReadonlySet<string> {
  const set = new Set<string>();
  const byName = new Map<string, Ref>(refs.map((r) => [r.name, r]));
  const add = (name: RefName | undefined): void => {
    if (name === undefined) return;
    set.add(name);
    const upstream = byName.get(name)?.upstream;
    if (upstream !== undefined) set.add(upstream);
  };
  if (head.kind === 'branch') {
    // `isHead` (for-each-ref `%(HEAD)`) is the fallback when the head state lacks the ref.
    add(head.ref ?? refs.find((r) => r.isHead)?.name);
  }
  add(smartTargetCandidates.find((c) => byName.has(c)));
  return set;
}

function fromFilters(filters: GraphFilters, refs: readonly Ref[], head: HeadState): RefVisibility {
  const soloed = new Set<string>(filters.soloed);
  const hidden = new Set<string>(filters.hidden);
  const smart = soloed.size === 0 && filters.smart === true ? smartSet(refs, head) : undefined;
  const headBranch = head.kind === 'branch' ? head.ref : undefined;
  return {
    includeHead: soloed.size === 0 || (headBranch !== undefined && soloed.has(headBranch)),
    isVisible(ref: Ref): boolean {
      if (!isLabelRef(ref) || isRemoteHead(ref)) return false;
      if (soloed.has(ref.name)) return true;
      if (soloed.size > 0) return false;
      if (smart !== undefined && !smart.has(ref.name)) return false;
      if (hidden.has(ref.name)) return false;
      const kind = refKind(ref.name);
      if (filters.hideRemotes === true && kind === 'remoteBranch') return false;
      return !(filters.hideTags === true && kind === 'tag');
    },
  };
}

/** The commit a ref finally points at: the peeled target for annotated tags. */
export function refTarget(ref: Ref): Oid {
  return ref.peeled ?? ref.oid;
}

function toRevspec(oid: Oid): Revspec | undefined {
  const r = parseRevspec(oid);
  return r.ok ? r.value : undefined;
}

/**
 * Resolves the filters to the walk the graph source runs (Specification -> query).
 *
 * `include` lists the distinct commits of the visible refs (annotated tags peeled; refs to
 * trees or blobs skipped), HEAD's commit first when it is walked. Hidden refs are not
 * subtracted with `^ref` (that would also hide history they share with visible refs); they are
 * simply not walked. `exclude` is empty for these filters.
 *
 * @param order  `'topo'` with a commit-graph, `'date'` otherwise (decided by the caller).
 * @param limit  maximum number of commits of the first page, when given.
 */
export function resolveGraphQuery(
  filters: GraphFilters,
  refs: readonly Ref[],
  head: HeadState,
  order: 'topo' | 'date',
  limit?: number,
): GraphQuery {
  const visibility = fromFilters(filters, refs, head);
  const seen = new Set<string>();
  const include: Revspec[] = [];
  const add = (oid: Oid | undefined): void => {
    if (oid === undefined || seen.has(oid)) return;
    const rev = toRevspec(oid);
    if (rev === undefined) return;
    seen.add(oid);
    include.push(rev);
  };
  if (visibility.includeHead && head.kind !== 'unborn') add(head.oid);
  for (const ref of refs) {
    if (!visibility.isVisible(ref)) continue;
    if (ref.objectType === 'tree' || ref.objectType === 'blob') continue;
    add(refTarget(ref));
  }
  const authors = (filters.authors ?? []).filter((a) => a.trim() !== '');
  return {
    include,
    exclude: [],
    order,
    ...(limit === undefined ? {} : { limit }),
    ...(filters.firstParent === true ? { firstParent: true } : {}),
    ...(authors.length > 0 ? { authors } : {}),
  };
}
