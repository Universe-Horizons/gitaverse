/**
 * `SnapshotStore`: repository snapshots (Memento) as a chain of commits under the single ref
 * `refs/git-averse/undo` (architecture.md §13).
 *
 * A snapshot commit's tree holds `meta.json` (HEAD, time, what was captured), `refs` (the packed
 * refs blob) and, when captured, `index` (the index tree). Its parents are the previous snapshot,
 * the HEAD commit and the backup commit, so everything a snapshot needs stays reachable through
 * `git gc` from one ref that `RefsPort` never lists. The commit message names the previous
 * snapshot explicitly (`previous: <oid>` or `previous: none`), so walking the chain never
 * mistakes the HEAD parent of the oldest snapshot for a snapshot.
 */
import { z } from 'zod';

import {
  parseOid,
  parseRefName,
  parseRepoRelativePath,
  parseRevspec,
  type HeadState,
  type Oid,
  type RefName,
  type RepoRelativePath,
  type TreeEntry,
} from '@git-averse/domain';
import {
  invariant,
  linkSignals,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, Pathspec } from '@git-averse/ports';

import type { UndoBackupStrategy } from './backup.js';
import { abortedResult } from './internal/abort.js';
import { decodeRefs, encodeRefs, type RefsContent } from './internal/refs-blob.js';
import { readRefs, recordHead } from './internal/state.js';
import { fail, isAbort } from './internal/support.js';
import type { CommandContext, RepoSnapshot, Warning } from './types.js';

/** The one ref that keeps every snapshot reachable. */
export const undoRefName = 'refs/git-averse/undo';

/** What {@link SnapshotStore.take} captures. */
export interface SnapshotSpec {
  /** Refs to record: every ref, or exactly these names (missing ones recorded as absent). */
  readonly refs: 'all' | readonly RefName[];
  /** Capture the index tree (skipped with a warning when the index is not mergeable). */
  readonly index: boolean;
  /** Paths whose dirty worktree files are backed up, or `false`. */
  readonly backupPaths: readonly Pathspec[] | false;
  /** Additive: include ignored files in the backup (default false). */
  readonly includeIgnored?: boolean;
}

/** Tuning of {@link SnapshotStore}. */
export interface SnapshotStoreOptions {
  /** Backup strategy; without one, requested backups are skipped with a warning. */
  readonly backup?: UndoBackupStrategy;
  /** Size cap of a backup (default 64 MiB). */
  readonly maxBackupBytes?: number;
  /** Longest chain walk of `read`/`list`/`prune` (default 10 000 snapshots). */
  readonly maxWalk?: number;
}

const metaSchema = z.object({
  v: z.literal(1),
  worktree: z.string(),
  head: z.object({
    kind: z.enum(['branch', 'detached', 'unborn']),
    ref: z.string().optional(),
    oid: z.string().optional(),
  }),
  at: z.number(),
  refsMode: z.enum(['all', 'list']),
  indexCaptured: z.boolean(),
  indexTree: z.string().optional(),
  backup: z.string().optional(),
  backupPaths: z.array(z.string()),
  warnings: z.array(
    z.object({
      code: z.string(),
      message: z.object({ key: z.string(), fallback: z.string() }),
      details: z.record(z.union([z.string(), z.number(), z.boolean()])).optional(),
    }),
  ),
});
type Meta = z.infer<typeof metaSchema>;

const subject = 'git-averse snapshot';
const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: false });

/** One link of the chain, as read by a walk. */
interface ChainLink {
  readonly commit: Oid;
  readonly tree: Oid;
  readonly previous: Oid | null;
  /** Parents other than the previous snapshot (HEAD commit, backup commit). */
  readonly others: readonly Oid[];
}

const name = (s: string): RepoRelativePath => {
  const p = parseRepoRelativePath(s);
  invariant(p.ok, `invalid snapshot entry name ${s}`);
  return p.value;
};
const entryNames = { meta: name('meta.json'), refs: name('refs'), index: name('index') } as const;

function message(previous: Oid | null): string {
  return `${subject}\n\nprevious: ${previous ?? 'none'}\n`;
}

/** Parses `previous: <oid>|none` from a snapshot commit; `undefined` when not a snapshot. */
function previousOf(subjectLine: string, body: string): Oid | null | undefined {
  if (subjectLine !== subject) return undefined;
  const m = /^previous: (\S+)$/m.exec(body);
  if (m?.[1] === undefined) return undefined;
  if (m[1] === 'none') return null;
  const oid = parseOid(m[1]);
  return oid.ok ? oid.value : undefined;
}

function toSnapshot(id: Oid, commit: Oid, refs: Oid, meta: Meta): Result<RepoSnapshot> {
  const head: { kind: HeadState['kind']; ref?: RefName; oid?: Oid } = { kind: meta.head.kind };
  if (meta.head.ref !== undefined) {
    const r = parseRefName(meta.head.ref);
    if (!r.ok) return r;
    head.ref = r.value;
  }
  if (meta.head.oid !== undefined) {
    const r = parseOid(meta.head.oid);
    if (!r.ok) return r;
    head.oid = r.value;
  }
  const optionalOid = (s: string | undefined): Result<Oid | undefined> =>
    s === undefined ? ok(undefined) : parseOid(s);
  const indexTree = optionalOid(meta.indexTree);
  if (!indexTree.ok) return indexTree;
  const backup = optionalOid(meta.backup);
  if (!backup.ok) return backup;
  // The worktree path was recorded from `RepositoryInfo` (a `RepoPath`) when the snapshot was taken.
  const worktree = meta.worktree as RepoSnapshot['worktree'];
  return ok({
    id,
    worktree,
    head,
    refs,
    refsMode: meta.refsMode,
    indexCaptured: meta.indexCaptured,
    ...(indexTree.value === undefined ? {} : { indexTree: indexTree.value }),
    ...(backup.value === undefined ? {} : { backup: backup.value }),
    backupPaths: meta.backupPaths,
    at: meta.at,
    commit,
    warnings: meta.warnings.map((w) => ({
      code: w.code,
      message: { key: w.message.key, fallback: w.message.fallback },
      ...(w.details === undefined ? {} : { details: w.details }),
    })),
  });
}

/** Runs `fn` with a context whose signal also follows `o.signal`. */
async function withOptions<T>(
  ctx: CommandContext,
  o: CallOptions | undefined,
  fn: (c: CommandContext) => AsyncResult<T>,
): AsyncResult<T> {
  if (o?.signal === undefined) return fn(ctx);
  const linked = linkSignals(ctx.signal, o.signal);
  try {
    return await fn({ ...ctx, signal: linked.signal });
  } finally {
    linked.release();
  }
}

/**
 * Takes, reads and prunes snapshots. Callers hold the repository write lock (the command
 * executor does); the chain ref is still updated compare-and-swap, so a concurrent writer in
 * another process makes `take` retry instead of losing a link.
 */
export class SnapshotStore {
  readonly #clock: ClockPort;
  readonly #backup: UndoBackupStrategy | undefined;
  readonly #maxBackupBytes: number;
  readonly #maxWalk: number;

  constructor(clock: ClockPort, opts: SnapshotStoreOptions = {}) {
    this.#clock = clock;
    this.#backup = opts.backup;
    this.#maxBackupBytes = opts.maxBackupBytes ?? 64 * 1024 * 1024;
    this.#maxWalk = opts.maxWalk ?? 10_000;
  }

  /**
   * Records HEAD, the refs in `spec.refs` (one packed blob, also for `'all'`), the index tree
   * and a backup of dirty `backupPaths`, and appends the snapshot commit to the chain.
   *
   * @returns the snapshot; Err from the engine ports, `Cancelled`/`Timeout` on abort. An
   * unmergeable index or a backup above the size cap is not an error: the snapshot says so in
   * `indexCaptured` / `warnings`.
   */
  take(ctx: CommandContext, spec: SnapshotSpec, o?: CallOptions): AsyncResult<RepoSnapshot> {
    return withOptions(ctx, o, (c) => this.#take(c, spec));
  }

  async #take(ctx: CommandContext, spec: SnapshotSpec): AsyncResult<RepoSnapshot> {
    const repo = ctx.session.info;
    const o = { signal: ctx.signal };
    const at = this.#clock.now();
    const warnings: Warning[] = [];

    const head = await ctx.engine.discovery.head(repo, o);
    if (!head.ok) return head;
    const refs = await readRefs(ctx, spec.refs === 'all' ? 'all' : spec.refs);
    if (!refs.ok) return refs;
    const refsContent: RefsContent = {
      mode: spec.refs === 'all' ? 'all' : 'list',
      refs: refs.value,
    };

    let indexTree: Oid | undefined;
    if (spec.index) {
      const tree = await ctx.engine.refUpdate.writeTree(repo, {}, o);
      if (tree.ok) indexTree = tree.value;
      else if (isAbort(tree.error)) return tree;
      else {
        warnings.push({
          code: 'undo.indexNotCaptured',
          message: {
            key: 'commands.undo.indexNotCaptured',
            fallback: 'The index has unmerged entries; undo will not restore it.',
          },
          details: { reason: tree.error.code },
        });
      }
    }

    let backup: Oid | undefined;
    let backupPaths: readonly string[] = [];
    if (spec.backupPaths !== false && spec.backupPaths.length > 0) {
      if (this.#backup === undefined) {
        warnings.push({
          code: 'undo.backupUnavailable',
          message: {
            key: 'commands.undo.backupUnavailable',
            fallback: 'No backup of discarded worktree changes could be taken.',
          },
        });
      } else {
        ctx.progress({ phase: 'backup' });
        const b = await this.#backup.captureDetailed(ctx, spec.backupPaths, {
          includeIgnored: spec.includeIgnored === true,
          maxBytes: this.#maxBackupBytes,
        });
        if (!b.ok) return b;
        if (b.value.kind === 'tooLarge') {
          warnings.push({
            code: 'undo.backupTooLarge',
            message: {
              key: 'commands.undo.backupTooLarge',
              fallback: 'The discarded changes are too large to back up; undo cannot restore them.',
            },
            details: { bytes: b.value.bytes, maxBytes: b.value.maxBytes },
          });
        } else if (b.value.kind === 'captured') {
          backup = b.value.commit;
          backupPaths = b.value.paths;
          if (b.value.skipped.length > 0) {
            warnings.push({
              code: 'undo.backupPartial',
              message: {
                key: 'commands.undo.backupPartial',
                fallback: 'Some discarded files could not be backed up.',
              },
              details: { skipped: b.value.skipped.length },
            });
          }
        }
      }
    }

    const refsBlob = await ctx.engine.refUpdate.hashObject(
      repo,
      encoder.encode(encodeRefs(refsContent)),
      { write: true },
      o,
    );
    if (!refsBlob.ok) return refsBlob;
    const meta: Meta = {
      v: 1,
      worktree: repo.worktree ?? repo.gitDir,
      head: recordHead(head.value),
      at,
      refsMode: refsContent.mode,
      indexCaptured: indexTree !== undefined,
      ...(indexTree === undefined ? {} : { indexTree }),
      ...(backup === undefined ? {} : { backup }),
      backupPaths: [...backupPaths],
      warnings: warnings.map((w) => ({
        code: w.code,
        message: { key: w.message.key, fallback: w.message.fallback },
        ...(w.details === undefined ? {} : { details: { ...w.details } }),
      })),
    };
    const metaBlob = await ctx.engine.refUpdate.hashObject(
      repo,
      encoder.encode(`${JSON.stringify(meta)}\n`),
      { write: true },
      o,
    );
    if (!metaBlob.ok) return metaBlob;
    const entries: TreeEntry[] = [
      { path: entryNames.meta, mode: '100644', type: 'blob', oid: metaBlob.value },
      { path: entryNames.refs, mode: '100644', type: 'blob', oid: refsBlob.value },
    ];
    if (indexTree !== undefined) {
      entries.push({ path: entryNames.index, mode: '040000', type: 'tree', oid: indexTree });
    }
    const tree = await ctx.engine.refUpdate.mktree(repo, entries, o);
    if (!tree.ok) return tree;

    const others: Oid[] = [];
    if (head.value.oid !== undefined) others.push(head.value.oid);
    if (backup !== undefined && !others.includes(backup)) others.push(backup);

    for (let attempt = 0; ; attempt++) {
      const tip = await this.#tip(ctx);
      if (!tip.ok) return tip;
      const parents =
        tip.value === null ? others : [tip.value, ...others.filter((p) => p !== tip.value)];
      const commit = await ctx.engine.refUpdate.commitTree(
        repo,
        tree.value,
        parents,
        message(tip.value),
        o,
      );
      if (!commit.ok) return commit;
      const moved = await this.#moveTip(ctx, commit.value, tip.value, 'git-averse: snapshot');
      if (moved.ok) {
        const snap = toSnapshot(tree.value, commit.value, refsBlob.value, meta);
        return snap;
      }
      if (moved.error.code !== 'PreconditionFailed' || attempt >= 2) return moved;
    }
  }

  /**
   * The snapshot with `id`, found by walking the chain from its tip (newest first). `hint`
   * (a snapshot commit recorded earlier) is tried first; prune rewrites commits, so a stale
   * hint just falls back to the walk.
   *
   * @returns Err with `NotFound` when no snapshot has this id (pruned, or never taken here).
   */
  read(
    ctx: CommandContext,
    id: string,
    o?: CallOptions & { readonly hint?: string },
  ): AsyncResult<RepoSnapshot> {
    return withOptions(ctx, o, async (c) => {
      if (o?.hint !== undefined) {
        const hint = parseOid(o.hint);
        if (hint.ok) {
          const link = await this.#link(c, hint.value);
          if (link.ok && link.value?.tree === id) return this.#load(c, link.value);
          if (!link.ok && isAbort(link.error)) return link;
        }
      }
      let found: RepoSnapshot | undefined;
      const walked = await this.#walk(c, async (link) => {
        if (link.tree !== id) return ok(true);
        const snap = await this.#load(c, link);
        if (!snap.ok) return snap;
        found = snap.value;
        return ok(false);
      });
      if (!walked.ok) return walked;
      return found === undefined
        ? fail('NotFound', 'snapshot.notFound', 'The snapshot no longer exists.', { id })
        : ok(found);
    });
  }

  /** Additive: every snapshot of the chain, newest first. */
  list(ctx: CommandContext, o?: CallOptions): AsyncResult<readonly RepoSnapshot[]> {
    return withOptions(ctx, o, async (c) => {
      const out: RepoSnapshot[] = [];
      const walked = await this.#walk(c, async (link) => {
        const snap = await this.#load(c, link);
        if (!snap.ok) return snap;
        out.push(snap.value);
        return ok(true);
      });
      return walked.ok ? ok(out) : walked;
    });
  }

  /** Additive: the decoded refs blob of a snapshot. */
  refsOf(ctx: CommandContext, snap: RepoSnapshot, o?: CallOptions): AsyncResult<RefsContent> {
    return withOptions(ctx, o, async (c) => {
      const rev = parseRevspec(snap.commit);
      if (!rev.ok) return rev;
      const blob = await c.engine.blob.read(
        c.session.info,
        rev.value,
        entryNames.refs,
        {},
        {
          signal: c.signal,
        },
      );
      if (!blob.ok) return blob;
      return decodeRefs(decoder.decode(blob.value.bytes));
    });
  }

  /**
   * Keeps the newest `keep.count` snapshots that are at most `keep.days` old and rewrites the
   * chain without the others (they become unreachable and `gc` removes them). Snapshot ids are
   * unchanged. No-op when nothing is dropped; deletes the chain ref when everything is.
   *
   * @returns Err with `PreconditionFailed` when the chain moved during the prune (retry later).
   */
  prune(
    ctx: CommandContext,
    keep: { readonly count: number; readonly days: number },
    o?: CallOptions,
  ): AsyncResult<void> {
    return withOptions(ctx, o, async (c) => {
      const tip = await this.#tip(c);
      if (!tip.ok) return tip;
      if (tip.value === null) return ok(undefined);
      const links: { link: ChainLink; at: number }[] = [];
      const walked = await this.#walk(c, async (link) => {
        const snap = await this.#load(c, link);
        if (!snap.ok) return snap;
        links.push({ link, at: snap.value.at });
        return ok(true);
      });
      if (!walked.ok) return walked;
      const cutoff = this.#clock.now() - Math.max(0, keep.days) * 86_400_000;
      const count = Math.max(0, Math.floor(keep.count));
      const kept = links.filter((l, i) => i < count && l.at >= cutoff);
      if (kept.length === links.length) return ok(undefined);
      if (kept.length === 0) {
        const undo = parseRefName(undoRefName);
        if (!undo.ok) return undo;
        const r = await c.engine.refUpdate.delete(c.session.info, undo.value, tip.value, {
          signal: c.signal,
        });
        return r;
      }
      let previous: Oid | null = null;
      for (const { link } of [...kept].reverse()) {
        if (c.signal.aborted) return abortedResult(c.signal);
        const parents: Oid[] = previous === null ? [...link.others] : [previous, ...link.others];
        const commit = await c.engine.refUpdate.commitTree(
          c.session.info,
          link.tree,
          parents,
          message(previous),
          { signal: c.signal },
        );
        if (!commit.ok) return commit;
        previous = commit.value;
      }
      if (previous === null) return ok(undefined);
      return this.#moveTip(c, previous, tip.value, 'git-averse: prune snapshots');
    });
  }

  async #tip(ctx: CommandContext): AsyncResult<Oid | null> {
    const rev = parseRevspec(undoRefName);
    if (!rev.ok) return rev;
    const r = await ctx.engine.log.revParse(ctx.session.info, rev.value, { signal: ctx.signal });
    if (r.ok) return r;
    return r.error.code === 'UnknownRevision' || r.error.code === 'NotFound' ? ok(null) : r;
  }

  async #moveTip(
    ctx: CommandContext,
    next: Oid,
    expected: Oid | null,
    reason: string,
  ): AsyncResult<void> {
    const undo = parseRefName(undoRefName);
    if (!undo.ok) return undo;
    return ctx.engine.refUpdate.update(ctx.session.info, undo.value, next, expected, reason, {
      signal: ctx.signal,
    });
  }

  /** Reads one snapshot commit; `null` when the commit is not a snapshot commit. */
  async #link(ctx: CommandContext, oid: Oid): AsyncResult<ChainLink | null> {
    const c = await ctx.engine.log.commit(ctx.session.info, oid, { signal: ctx.signal });
    if (!c.ok) return c;
    const previous = previousOf(c.value.subject, c.value.body);
    if (previous === undefined) return ok(null);
    if (previous !== null && c.value.parents[0] !== previous) return ok(null);
    return ok({
      commit: c.value.oid,
      tree: c.value.tree,
      previous,
      others: previous === null ? c.value.parents : c.value.parents.slice(1),
    });
  }

  /** Visits the chain newest first until `visit` returns `ok(false)`. */
  async #walk(
    ctx: CommandContext,
    visit: (link: ChainLink) => AsyncResult<boolean>,
  ): AsyncResult<void> {
    const tip = await this.#tip(ctx);
    if (!tip.ok) return tip;
    let next = tip.value;
    for (let i = 0; next !== null && i < this.#maxWalk; i++) {
      if (ctx.signal.aborted) return abortedResult(ctx.signal);
      const link = await this.#link(ctx, next);
      if (!link.ok) return link;
      if (link.value === null) {
        return fail('ParseError', 'snapshot.chainBroken', 'The undo snapshot chain is damaged.', {
          commit: next,
        });
      }
      const go = await visit(link.value);
      if (!go.ok) return go;
      if (!go.value) return ok(undefined);
      next = link.value.previous;
    }
    return ok(undefined);
  }

  async #load(ctx: CommandContext, link: ChainLink): AsyncResult<RepoSnapshot> {
    const rev = parseRevspec(link.commit);
    if (!rev.ok) return rev;
    const repo = ctx.session.info;
    const o = { signal: ctx.signal };
    const meta = await ctx.engine.blob.read(repo, rev.value, entryNames.meta, {}, o);
    if (!meta.ok) return meta;
    let json: unknown;
    try {
      json = JSON.parse(decoder.decode(meta.value.bytes));
    } catch {
      return fail('ParseError', 'snapshot.meta', 'A snapshot has unreadable metadata.', {
        commit: link.commit,
      });
    }
    const parsed = metaSchema.safeParse(json);
    if (!parsed.success) {
      return fail('ParseError', 'snapshot.meta', 'A snapshot has unreadable metadata.', {
        commit: link.commit,
      });
    }
    const refsOid = await this.#entryOid(ctx, link.commit, entryNames.refs);
    if (!refsOid.ok) return refsOid;
    return toSnapshot(link.tree, link.commit, refsOid.value, parsed.data);
  }

  async #entryOid(ctx: CommandContext, commit: Oid, path: RepoRelativePath): AsyncResult<Oid> {
    const rev = parseRevspec(commit);
    if (!rev.ok) return rev;
    const entries = await ctx.engine.blob.lsTree(ctx.session.info, rev.value, undefined, {
      signal: ctx.signal,
    });
    if (!entries.ok) return entries;
    const e = entries.value.find((x) => x.path === path);
    return e === undefined
      ? fail('ParseError', 'snapshot.entry', 'A snapshot lacks an entry.', { path })
      : ok(e.oid);
  }
}
