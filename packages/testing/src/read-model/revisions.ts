/**
 * Revision resolution for the in-memory read model: the subset of gitrevisions(7) that unit
 * tests use. Supported: full and abbreviated (≥ 4 hex digits, unique) commit ids; `HEAD` and
 * `@`; full ref names and the short forms git tries (`refs/<x>`, `refs/tags/<x>`,
 * `refs/heads/<x>`, `refs/remotes/<x>`, `refs/remotes/<x>/HEAD`), tried before an abbreviated
 * id as git does; `stash@{n}`; and any chain of
 * `~<n>`, `^<n>`, `^`, `~`, `^{}` and `^{commit}` suffixes. Ranges and reflog dates are not
 * revisions here (`UnknownRevision`).
 */
import type { Oid, Ref, StashRef } from '@git-averse/domain';
import { ok, type Result } from '@git-averse/kernel';

import { fakeErr } from '../internal/errors.js';

import type { CommitIndex } from './commit-index.js';

/** What the resolver needs to know about the repository. */
export interface RevisionContext {
  readonly index: CommitIndex;
  readonly refs: readonly Ref[];
  readonly stashes: readonly StashRef[];
  /** HEAD's commit, `undefined` when unborn. */
  readonly head: Oid | undefined;
}

function unknown(rev: string): Result<never> {
  return fakeErr('UnknownRevision', 'revision.unknown', 'Unknown revision.', { revision: rev });
}

/** The commit an existing ref finally points at (annotated tags are peeled). */
export function refTargetOid(ref: Ref): Oid {
  return ref.peeled ?? ref.oid;
}

/** Looks up a ref by full name or by git's short-name rules. */
export function findRef(refs: readonly Ref[], name: string): Ref | undefined {
  const candidates = [
    name,
    `refs/${name}`,
    `refs/tags/${name}`,
    `refs/heads/${name}`,
    `refs/remotes/${name}`,
    `refs/remotes/${name}/HEAD`,
  ];
  for (const c of candidates) {
    const r = refs.find((x) => x.name === c);
    if (r !== undefined) return r;
  }
  return undefined;
}

function resolveBase(ctx: RevisionContext, base: string, rev: string): Result<Oid> {
  if (base === 'HEAD' || base === '@') return ctx.head === undefined ? unknown(rev) : ok(ctx.head);
  const stash = /^(?:refs\/)?stash@\{(\d+)\}$/.exec(base);
  if (stash?.[1] !== undefined) {
    const n = Number(stash[1]);
    const s = ctx.stashes.find((x) => x.index === n);
    return s === undefined ? unknown(rev) : ok(s.oid);
  }
  if (base === 'stash' || base === 'refs/stash') {
    const s = ctx.stashes.find((x) => x.index === 0);
    if (s !== undefined) return ok(s.oid);
  }
  const hex = /^[0-9a-fA-F]{4,64}$/.test(base) ? base.toLowerCase() : undefined;
  // git's order (get_oid_basic): a full object id, then refs, then an abbreviated id; a ref
  // spelled like a hex prefix wins over the abbreviation.
  if (hex !== undefined && (hex.length === 40 || hex.length === 64)) {
    // Lower-case hex of the canonical length is the Oid invariant.
    const full = hex as Oid;
    if (exists(ctx, full)) return ok(full);
  }
  const ref = findRef(ctx.refs, base);
  if (ref !== undefined) return ok(refTargetOid(ref));
  if (hex !== undefined) {
    const matches = ctx.index.byPrefix(hex);
    if (matches.length === 1 && matches[0] !== undefined) return ok(matches[0]);
    if (matches.length > 1) {
      return fakeErr('UnknownRevision', 'revision.ambiguous', 'Ambiguous abbreviated object id.', {
        revision: rev,
      });
    }
  }
  return unknown(rev);
}

/**
 * Resolves `rev` to a commit id in `ctx`.
 *
 * @returns Err with `UnknownRevision` when the base or any step does not exist.
 */
export function resolveRevision(ctx: RevisionContext, rev: string): Result<Oid> {
  const m = /^(.*?)((?:\^\{\w*\}|[~^]\d*)*)$/.exec(rev);
  const base = m?.[1] ?? rev;
  const suffix = m?.[2] ?? '';
  if (base === '' || rev.includes('..') || rev.includes(':')) return unknown(rev);
  const start = resolveBase(ctx, base, rev);
  if (!start.ok) return start;
  let current = start.value;
  for (const step of suffix.match(/\^\{\w*\}|[~^]\d*/g) ?? []) {
    if (step === '^{}' || step === '^{commit}') continue;
    if (step.startsWith('^{')) return unknown(rev);
    const op = step.charAt(0);
    const n = step.length > 1 ? Number(step.slice(1)) : 1;
    if (op === '~') {
      for (let i = 0; i < n; i++) {
        const p = parentsOf(ctx, current)[0];
        if (p === undefined || !exists(ctx, p)) return unknown(rev);
        current = p;
      }
    } else if (n > 0) {
      const p = parentsOf(ctx, current)[n - 1];
      if (p === undefined || !exists(ctx, p)) return unknown(rev);
      current = p;
    }
  }
  if (!exists(ctx, current)) return unknown(rev);
  return ok(current);
}

/**
 * Parents of a commit, or of a stash entry (whose commits are not in the commit list, as in
 * git-fixtures snapshots): base, index and, when present, untracked commit.
 */
function parentsOf(ctx: RevisionContext, oid: Oid): readonly Oid[] {
  const c = ctx.index.get(oid);
  if (c !== undefined) return c.parents;
  const s = ctx.stashes.find((x) => x.oid === oid);
  if (s === undefined) {
    // The index (and untracked) commit of a stash has the stash base as its only parent.
    const owner = ctx.stashes.find((x) => x.indexOid === oid || x.untrackedOid === oid);
    return owner === undefined ? [] : [owner.baseOid];
  }
  return s.untrackedOid === undefined
    ? [s.baseOid, s.indexOid]
    : [s.baseOid, s.indexOid, s.untrackedOid];
}

/** True for a known commit or a commit of a stash entry. */
function exists(ctx: RevisionContext, oid: Oid): boolean {
  return (
    ctx.index.has(oid) ||
    ctx.stashes.some((s) => s.oid === oid || s.indexOid === oid || s.untrackedOid === oid)
  );
}
