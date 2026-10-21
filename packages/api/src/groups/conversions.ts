/**
 * Wire parameters to domain values. Parameter schemas already validated the strings; the
 * domain `parse*` functions brand them (brands are never built any other way).
 */
import {
  parseOid,
  parseRefName,
  parseRepoId,
  parseRepoRelativePath,
  parseRevspec,
  type DiffOptions,
  type GraphFilters,
  type Oid,
  type RefName,
  type RepoId,
  type RepoRelativePath,
  type Revspec,
} from '@git-averse/domain';
import { AppError, err, ok, type Result } from '@git-averse/kernel';
import type { CommitQuery, DiffSpec, Pathspec } from '@git-averse/ports';

import type {
  CommitQueryParam,
  DiffOptionsParam,
  DiffSpecParam,
  GraphFiltersParam,
} from '../schemas/methods.js';

/** Parses every item; the first failure wins. */
export function parseAll<T>(
  items: readonly string[],
  parse: (s: string) => Result<T>,
): Result<T[]> {
  const out: T[] = [];
  for (const item of items) {
    const r = parse(item);
    if (!r.ok) return r;
    out.push(r.value);
  }
  return ok(out);
}

export const toOid = (s: string): Result<Oid> => parseOid(s);
export const toRefName = (s: string): Result<RefName> => parseRefName(s);
export const toRevspec = (s: string): Result<Revspec> => parseRevspec(s);
export const toRepoId = (s: string): Result<RepoId> => parseRepoId(s);
export const toPath = (s: string): Result<RepoRelativePath> => parseRepoRelativePath(s);

/** Wire filters to `GraphFilters` (missing lists are empty). */
export function toFilters(p: GraphFiltersParam | undefined): Result<GraphFilters> {
  if (p === undefined) return ok({ hidden: [], soloed: [] });
  const hidden = parseAll(p.hidden ?? [], toRefName);
  if (!hidden.ok) return hidden;
  const soloed = parseAll(p.soloed ?? [], toRefName);
  if (!soloed.ok) return soloed;
  const out: { -readonly [K in keyof GraphFilters]: GraphFilters[K] } = {
    hidden: hidden.value,
    soloed: soloed.value,
  };
  if (p.hideRemotes !== undefined) out.hideRemotes = p.hideRemotes;
  if (p.hideTags !== undefined) out.hideTags = p.hideTags;
  if (p.hideStashes !== undefined) out.hideStashes = p.hideStashes;
  if (p.smart !== undefined) out.smart = p.smart;
  if (p.authors !== undefined) out.authors = p.authors.slice();
  if (p.firstParent !== undefined) out.firstParent = p.firstParent;
  return ok(out);
}

/** Wire diff spec to `DiffSpec`. */
export function toDiffSpec(p: DiffSpecParam): Result<DiffSpec> {
  switch (p.kind) {
    case 'worktree':
    case 'index':
    case 'head':
      return ok({ kind: p.kind });
    case 'commit': {
      const oid = toOid(p.oid);
      if (!oid.ok) return oid;
      if (p.parent === undefined) return ok({ kind: 'commit', oid: oid.value });
      if (p.parent === 'first' || p.parent === 'all') {
        return ok({ kind: 'commit', oid: oid.value, parent: p.parent });
      }
      const parent = toOid(p.parent);
      return parent.ok ? ok({ kind: 'commit', oid: oid.value, parent: parent.value }) : parent;
    }
    case 'range': {
      const from = toRevspec(p.from);
      if (!from.ok) return from;
      const to = toRevspec(p.to);
      return to.ok ? ok({ kind: 'range', from: from.value, to: to.value }) : to;
    }
    case 'stash':
      return ok({ kind: 'stash', index: p.index });
    case 'commitVsWorktree': {
      const oid = toOid(p.oid);
      return oid.ok ? ok({ kind: 'commitVsWorktree', oid: oid.value }) : oid;
    }
  }
}

/** Wire diff options to `DiffOptions` (undefined fields left out). */
export function toDiffOptions(p: DiffOptionsParam | undefined): DiffOptions {
  const out: { -readonly [K in keyof DiffOptions]: DiffOptions[K] } = {};
  if (p === undefined) return out;
  if (p.ignoreWhitespace !== undefined) out.ignoreWhitespace = p.ignoreWhitespace;
  if (p.context !== undefined) out.context = p.context;
  if (p.renames !== undefined) out.renames = p.renames;
  if (p.copies !== undefined) out.copies = p.copies;
  if (p.renameLimit !== undefined) out.renameLimit = p.renameLimit;
  if (p.algorithm !== undefined) out.algorithm = p.algorithm;
  if (p.maxBytes !== undefined) out.maxBytes = p.maxBytes;
  return out;
}

/** Wire commit query to `CommitQuery`. */
export function toCommitQuery(p: CommitQueryParam): Result<CommitQuery> {
  const out: { -readonly [K in keyof CommitQuery]: CommitQuery[K] } = {};
  if (p.text !== undefined) out.text = p.text;
  if (p.textIn !== undefined) out.textIn = p.textIn.slice();
  if (p.pickaxe !== undefined) {
    out.pickaxe =
      p.pickaxe.regex === undefined
        ? { text: p.pickaxe.text }
        : { text: p.pickaxe.text, regex: p.pickaxe.regex };
  }
  if (p.grepRegex !== undefined) out.grepRegex = p.grepRegex;
  if (p.authors !== undefined) out.authors = p.authors.slice();
  if (p.paths !== undefined) {
    out.paths = p.paths.map((x): Pathspec =>
      x.magic === undefined ? { path: x.path } : { path: x.path, magic: x.magic },
    );
  }
  if (p.since !== undefined) out.since = p.since;
  if (p.until !== undefined) out.until = p.until;
  if (p.refs !== undefined) {
    if (p.refs === 'all') out.refs = 'all';
    else {
      const refs = parseAll(p.refs, toRevspec);
      if (!refs.ok) return refs;
      out.refs = refs.value;
    }
  }
  if (p.shaPrefix !== undefined) out.shaPrefix = p.shaPrefix;
  return ok(out);
}

/** `NotFound` for a repository id that is not open. */
export function repoNotOpen(repoId: string): Result<never> {
  return err(
    AppError.create({
      code: 'NotFound',
      message: {
        key: 'error.api.repoNotOpen',
        fallback: 'Repository {repoId} is not open.',
        params: { repoId },
      },
    }),
  );
}
