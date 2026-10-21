import {
  refKind,
  shortRef,
  type HeadState,
  type Oid,
  type Ref,
  type RefName,
} from '../model/index.js';

import { refTarget, type RefVisibility } from './filters.js';

/**
 * An extra badge on a ref label, contributed by a {@link DecorationProvider}: a worktree
 * indicator, an open or merged pull request, a CI status, ...
 */
export interface Decoration {
  /** Badge type, e.g. `'worktree'`, `'pr'`, `'mergedPr'`, `'ci'`. */
  readonly kind: string;
  /** Short display text (a PR number, a worktree path, ...). */
  readonly text?: string;
  /** Provider-specific, serialisable attributes (url, state, ...). */
  readonly data?: Readonly<Record<string, string | number | boolean>>;
}

/** Plug-in point (F-004): adds badges to a ref's label. Providers must be pure and fast. */
export interface DecorationProvider {
  decorationsFor(ref: Ref): readonly Decoration[];
}

/** Kind of a row label. `head` is a detached HEAD (no ref). */
export type RowLabelKind = 'head' | 'branch' | 'remoteBranch' | 'tag';

/**
 * One label on a graph row. Labels of one commit are ordered: detached HEAD, the checked-out
 * branch, other local branches, remote branches, tags; alphabetically within each group.
 */
export interface RowLabel {
  readonly kind: RowLabelKind;
  /** The ref, absent for a detached HEAD. */
  readonly ref?: RefName;
  /** Display name (`main`, `origin/main`, `v1.0`, `HEAD`). */
  readonly name: string;
  /** This is the checked-out branch, or the detached HEAD. */
  readonly isHead: boolean;
  /**
   * Remote branches folded into this local branch label because they point at the same commit
   * and are its upstream or share its name (`main` + `origin/main` shown as one pill).
   */
  readonly grouped: readonly RefName[];
  /** Badges from the decoration providers, in provider order. */
  readonly decorations: readonly Decoration[];
}

const kindOrder: Readonly<Record<RowLabelKind, number>> = {
  head: 0,
  branch: 1,
  remoteBranch: 2,
  tag: 3,
};

function labelKind(ref: Ref): RowLabelKind | undefined {
  const kind = refKind(ref.name);
  switch (kind) {
    case 'branch':
    case 'remoteBranch':
    case 'tag':
      return kind;
    case 'stash':
    case 'note':
    case 'internal':
    case 'other':
      return undefined;
  }
}

function compareLabels(a: RowLabel, b: RowLabel): number {
  if (a.isHead !== b.isHead) return a.isHead ? -1 : 1;
  const k = kindOrder[a.kind] - kindOrder[b.kind];
  if (k !== 0) return k;
  return a.name < b.name ? -1 : a.name > b.name ? 1 : 0;
}

/** `origin/main` -> `main`; the remote part is the first path component. */
function remoteBranchName(short: string): string {
  const slash = short.indexOf('/');
  return slash < 0 ? short : short.slice(slash + 1);
}

/**
 * Builds the row labels of the graph (F-004): one label per visible ref, grouped per commit,
 * with badges from the plug-in {@link DecorationProvider}s.
 */
export class RefDecorator {
  readonly #providers: readonly DecorationProvider[];

  constructor(providers: readonly DecorationProvider[]) {
    this.#providers = providers;
  }

  /**
   * Labels by commit OID (annotated tags at their peeled commit). Refs the visibility hides,
   * stash, notes and internal refs get no label. A detached HEAD gets a `head` label; a
   * remote branch that points at the same commit as a local branch tracking it (or with the
   * same name) is folded into that branch's `grouped` list instead of its own label, unless
   * the local branch is hidden.
   */
  decorate(
    refs: readonly Ref[],
    head: HeadState,
    visibility: RefVisibility,
  ): Map<Oid, readonly RowLabel[]> {
    const visible = refs.filter((r) => labelKind(r) !== undefined && visibility.isVisible(r));
    const locals = new Map<string, Ref[]>();
    for (const r of visible) {
      if (refKind(r.name) !== 'branch') continue;
      const key = refTarget(r);
      const list = locals.get(key);
      if (list === undefined) locals.set(key, [r]);
      else list.push(r);
    }
    const groupedInto = new Map<RefName, RefName[]>();
    const folded = new Set<RefName>();
    for (const r of visible) {
      if (refKind(r.name) !== 'remoteBranch') continue;
      const candidates = locals.get(refTarget(r)) ?? [];
      const name = remoteBranchName(shortRef(r.name));
      const owner =
        candidates.find((l) => l.upstream === r.name) ??
        candidates.find((l) => shortRef(l.name) === name);
      if (owner === undefined) continue;
      folded.add(r.name);
      const list = groupedInto.get(owner.name);
      if (list === undefined) groupedInto.set(owner.name, [r.name]);
      else list.push(r.name);
    }

    const byOid = new Map<Oid, RowLabel[]>();
    const add = (oid: Oid, label: RowLabel): void => {
      const list = byOid.get(oid);
      if (list === undefined) byOid.set(oid, [label]);
      else list.push(label);
    };
    if (head.kind === 'detached' && head.oid !== undefined && visibility.includeHead) {
      add(head.oid, { kind: 'head', name: 'HEAD', isHead: true, grouped: [], decorations: [] });
    }
    for (const r of visible) {
      const kind = labelKind(r);
      if (kind === undefined || folded.has(r.name)) continue;
      const isHead =
        kind === 'branch' && (r.isHead || (head.kind !== 'detached' && head.ref === r.name));
      add(refTarget(r), {
        kind,
        ref: r.name,
        name: shortRef(r.name),
        isHead,
        grouped: (groupedInto.get(r.name) ?? []).sort(),
        decorations: this.#providers.flatMap((p) => p.decorationsFor(r)),
      });
    }
    const out = new Map<Oid, readonly RowLabel[]>();
    for (const [oid, labels] of byOid) out.set(oid, labels.sort(compareLabels));
    return out;
  }
}
