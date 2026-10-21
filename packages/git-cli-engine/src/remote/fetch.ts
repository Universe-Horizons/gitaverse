/** `git fetch --progress` with prune, tags, refspecs and depth (F-073, F-082). */
import { parseOid, type Oid, type RepositoryInfo } from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import { callOptions, text, type RemoteContext } from './internal/context.js';
import type { LockScope } from './internal/locks.js';
import { runNetwork } from './internal/network.js';
import { startOperation } from './internal/operation.js';
import { checkPositiveInt, checkRefspec, checkRemoteName, invalid } from './internal/validate.js';
import type {
  FetchOptions,
  FetchResult,
  NetworkOperation,
  NetworkOptions,
  RefChange,
} from './types.js';

/** Refs owned by the core (undo journal); never reported. */
const internalPrefix = 'refs/git-averse/';

/** Parses `for-each-ref --format=%(objectname) %(refname)` output. */
export function parseRefSnapshot(bytes: Uint8Array): ReadonlyMap<string, Oid> {
  const out = new Map<string, Oid>();
  for (const line of text(bytes).split('\n')) {
    const space = line.indexOf(' ');
    if (space <= 0) continue;
    const oid = parseOid(line.slice(0, space));
    const name = line.slice(space + 1);
    if (!oid.ok || name === '' || name.startsWith(internalPrefix)) continue;
    out.set(name, oid.value);
  }
  return out;
}

/** The refs that differ between two snapshots, sorted by name. */
export function diffSnapshots(
  before: ReadonlyMap<string, Oid>,
  after: ReadonlyMap<string, Oid>,
): RefChange[] {
  const changes: RefChange[] = [];
  for (const [ref, to] of after) {
    const from = before.get(ref);
    if (from === undefined) changes.push({ ref, kind: 'created', from: null, to });
    else if (from !== to) changes.push({ ref, kind: 'updated', from, to });
  }
  for (const [ref, from] of before) {
    if (!after.has(ref)) changes.push({ ref, kind: 'deleted', from, to: null });
  }
  return changes.sort((a, b) => (a.ref < b.ref ? -1 : a.ref > b.ref ? 1 : 0));
}

/** Every ref of `repo` (internal refs excluded). */
export async function snapshotRefs(
  ctx: RemoteContext,
  repo: RepositoryInfo,
  o?: CallOptions,
): AsyncResult<ReadonlyMap<string, Oid>> {
  const r = await ctx.run(
    ctx.git(repo).sub('for-each-ref').opt('--format', '%(objectname) %(refname)').readOnly(),
    o,
  );
  return r.ok ? ok(parseRefSnapshot(r.value.stdout)) : r;
}

/** Locks a fetch may leave behind: ref locks, `packed-refs.lock`, `shallow.lock`, `config.lock`. */
export function fetchLockScope(ctx: RemoteContext, repo: RepositoryInfo): LockScope {
  const p = ctx.path;
  return {
    files: [
      p.join(repo.commonDir, 'packed-refs.lock'),
      p.join(repo.commonDir, 'shallow.lock'),
      p.join(repo.commonDir, 'config.lock'),
    ],
    dirs: [p.join(repo.commonDir, 'refs')],
  };
}

interface ValidFetch {
  readonly args: readonly string[];
  readonly flags: readonly `-${string}`[];
  readonly depth?: number;
}

function validate(opts: FetchOptions): Result<ValidFetch> {
  const flags: `-${string}`[] = [];
  if (opts.prune === true || opts.pruneTags === true) flags.push('--prune');
  if (opts.pruneTags === true) flags.push('--prune-tags');
  if (opts.tags === true) flags.push('--tags');
  if (opts.tags === false) flags.push('--no-tags');
  if (opts.unshallow === true) {
    if (opts.depth !== undefined) {
      return err(invalid('depthUnshallow', 'depth and unshallow cannot be combined.'));
    }
    flags.push('--unshallow');
  }
  let depth: number | undefined;
  if (opts.depth !== undefined) {
    const d = checkPositiveInt(opts.depth, 'depth');
    if (!d.ok) return d;
    depth = d.value;
  }
  const refspecs = opts.refspecs ?? [];
  const args: string[] = [];
  if (opts.remotes === 'all') {
    if (refspecs.length > 0) {
      return err(invalid('refspecsAll', 'Refspecs need exactly one remote.'));
    }
    flags.push('--all');
  } else {
    if (opts.remotes.length === 0) {
      return err(invalid('noRemotes', 'Name at least one remote to fetch.'));
    }
    for (const r of opts.remotes) {
      const name = checkRemoteName(r);
      if (!name.ok) return name;
      args.push(name.value);
    }
    if (new Set(args).size !== args.length) {
      return err(invalid('duplicateRemote', 'A remote is named twice.'));
    }
    if (args.length > 1) {
      if (refspecs.length > 0) {
        return err(invalid('refspecsMultiple', 'Refspecs need exactly one remote.'));
      }
      flags.push('--multiple');
    }
    for (const s of refspecs) {
      const spec = checkRefspec(s);
      if (!spec.ok) return spec;
      args.push(spec.value);
    }
  }
  return ok({ args, flags, ...(depth === undefined ? {} : { depth }) });
}

/** Whether the read engine's `cat-file` pools are closed before this fetch. */
function disposePools(ctx: RemoteContext): boolean {
  const policy = ctx.deps.poolDisposal ?? 'win32';
  return policy === 'always' || (policy === 'win32' && ctx.deps.installation.platform === 'win32');
}

/** Starts `git fetch` (see `RemotePort.fetch`). */
export function fetch(
  ctx: RemoteContext,
  repo: RepositoryInfo,
  opts: FetchOptions,
  o?: NetworkOptions,
): NetworkOperation<FetchResult> {
  return startOperation(async (control) => {
    const valid = validate(opts);
    if (!valid.ok) return valid;
    const signalled = { ...o, signal: control.signal };
    if (disposePools(ctx)) await ctx.deps.pools.disposeFor(repo);
    const before = await snapshotRefs(ctx, repo, signalled);
    if (!before.ok) return before;
    let b = ctx.git(repo).sub('fetch').progress();
    for (const f of valid.value.flags) b = b.flag(f);
    if (valid.value.depth !== undefined) b = b.opt('--depth', String(valid.value.depth));
    for (const a of valid.value.args) b = b.arg(a);
    const r = await runNetwork(ctx, {
      builder: b,
      o,
      control,
      lockScope: fetchLockScope(ctx, repo),
    });
    if (!r.ok) return r;
    // The fetch is done; the refs read below must not be cancelled by a late abort.
    const after = await snapshotRefs(ctx, repo, callOptions(o));
    if (!after.ok) {
      ctx.logger.warn('remote.fetch.snapshotFailed', { code: after.error.code });
      return ok({ updates: [] });
    }
    return ok({ updates: diffSnapshots(before.value, after.value) });
  }, o?.signal);
}
