/**
 * `git clone --progress` (F-072): full, shallow (depth / since), partial (blobless, treeless,
 * blob size limit), sparse (cone) and bare clones, combined as a list of strategies.
 *
 * A clone is all-or-nothing: when git fails, is killed, or a follow-up step (sparse checkout)
 * fails, the destination is removed again (or emptied, when it was an existing empty
 * directory), so a later attempt starts clean.
 */
import { parseRepoPath, type RepoPath } from '@git-averse/domain';
import type { GitCommandBuilder } from '@git-averse/git-cli-exec';
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import { engineError, stderrOf, type RemoteContext } from './internal/context.js';
import { runNetwork } from './internal/network.js';
import { startOperation } from './internal/operation.js';
import {
  checkBranchName,
  checkPositiveInt,
  checkRemoteName,
  checkSparsePaths,
  checkUrl,
  invalid,
} from './internal/validate.js';
import type {
  CloneKind,
  CloneOptions,
  CloneResult,
  NetworkOperation,
  NetworkOptions,
} from './types.js';

/** What a strategy sees about the installation. */
interface StrategyEnv {
  readonly sparseCone: boolean;
}

/** One clone kind (Strategy pattern): validation, argv contribution and a follow-up step. */
export interface CloneStrategy {
  readonly kind: CloneKind;
  applies(opts: CloneOptions): boolean;
  validate(opts: CloneOptions, env: StrategyEnv): Result<undefined>;
  configure(b: GitCommandBuilder, opts: CloneOptions): GitCommandBuilder;
  /** Runs in the new repository after git clone succeeded. */
  after?(ctx: RemoteContext, dest: string, opts: CloneOptions, o?: CallOptions): AsyncResult<void>;
}

/** `--shallow-since` value for Unix seconds (`YYYY-MM-DD HH:MM:SS +0000`, git's date parser). */
export function shallowSinceDate(seconds: number): string {
  const d = new Date(seconds * 1000);
  const two = (n: number): string => String(n).padStart(2, '0');
  return (
    `${String(d.getUTCFullYear()).padStart(4, '0')}-${two(d.getUTCMonth() + 1)}-${two(d.getUTCDate())} ` +
    `${two(d.getUTCHours())}:${two(d.getUTCMinutes())}:${two(d.getUTCSeconds())} +0000`
  );
}

const valid: Result<undefined> = ok(undefined);

const bareStrategy: CloneStrategy = {
  kind: 'bare',
  applies: (opts) => opts.bare === true,
  validate: (opts) =>
    opts.sparsePaths !== undefined || opts.noCheckout === true || opts.recurseSubmodules === true
      ? err(invalid('bareCombination', 'A bare clone has no checkout, sparse paths or submodules.'))
      : valid,
  configure: (b) => b.flag('--bare'),
};

const shallowStrategy: CloneStrategy = {
  kind: 'shallow',
  applies: (opts) => opts.depth !== undefined || opts.since !== undefined,
  validate: (opts) => {
    if (opts.depth !== undefined) {
      const d = checkPositiveInt(opts.depth, 'depth');
      if (!d.ok) return d;
    }
    if (
      opts.since !== undefined &&
      (typeof opts.since !== 'number' || !Number.isSafeInteger(opts.since) || opts.since < 0)
    ) {
      return err(invalid('since', 'The shallow-since time must be Unix seconds.'));
    }
    return valid;
  },
  configure: (b, opts) => {
    let out = b;
    if (opts.depth !== undefined) out = out.opt('--depth', String(opts.depth));
    if (opts.since !== undefined) out = out.opt('--shallow-since', shallowSinceDate(opts.since));
    if (opts.recurseSubmodules === true) out = out.flag('--shallow-submodules');
    return out;
  },
};

function filterSpec(opts: CloneOptions): string {
  const f = opts.filter;
  if (f === undefined) return '';
  return typeof f === 'string' ? f : `blob:limit=${String(f.blobLimitBytes)}`;
}

const partialStrategy: CloneStrategy = {
  kind: 'partial',
  applies: (opts) => opts.filter !== undefined,
  validate: (opts) => {
    const f = opts.filter;
    if (f === 'blob:none' || f === 'tree:0') return valid;
    if (typeof f === 'object') {
      const n = checkPositiveInt(f.blobLimitBytes, 'blob size limit');
      return n.ok ? valid : n;
    }
    return err(invalid('filter', 'Unknown clone filter.'));
  },
  configure: (b, opts) => b.opt('--filter', filterSpec(opts)),
};

const sparseStrategy: CloneStrategy = {
  kind: 'sparse',
  applies: (opts) => opts.sparsePaths !== undefined,
  validate: (opts, env) => {
    if (!env.sparseCone) {
      return err(
        engineError('Unsupported', 'sparseCone', 'This git does not support cone sparse checkout.'),
      );
    }
    if (opts.noCheckout === true) {
      return err(invalid('sparseNoCheckout', 'Sparse paths need a checkout.'));
    }
    const p = checkSparsePaths(opts.sparsePaths ?? []);
    return p.ok ? valid : p;
  },
  configure: (b) => b.flag('--sparse'),
  after: async (ctx, dest, opts, o) => {
    const paths = checkSparsePaths(opts.sparsePaths ?? []);
    if (!paths.ok) return paths;
    return ctx.exec(
      ctx
        .git(null)
        .cwd(dest)
        .sub('sparse-checkout set')
        .flag('--cone')
        .flag('--stdin')
        .stdin(`${paths.value.join('\n')}\n`),
      o,
    );
  },
};

/** The strategies in argv order. `full` is implied when no shallow/partial/sparse applies. */
export const cloneStrategies: readonly CloneStrategy[] = [
  bareStrategy,
  shallowStrategy,
  partialStrategy,
  sparseStrategy,
];

/** The kinds a clone with `opts` combines. */
export function cloneKinds(opts: CloneOptions): CloneKind[] {
  const kinds = cloneStrategies.filter((s) => s.applies(opts)).map((s) => s.kind);
  return kinds.some((k) => k !== 'bare') ? kinds : ['full', ...kinds];
}

/** A local path (not a URL or scp-like address): git then ignores depth and filters. */
export function isLocalPath(url: string): boolean {
  if (/^[A-Za-z][A-Za-z0-9+.-]*:\/\//.test(url)) return false;
  if (/^[A-Za-z]:[\\/]/.test(url)) return true;
  if (/^[./\\~]/.test(url)) return true;
  // scp-like `host:path` (a colon before the first slash).
  const colon = url.indexOf(':');
  const slash = url.search(/[/\\]/);
  return !(colon > 0 && (slash < 0 || colon < slash));
}

interface Destination {
  readonly path: RepoPath;
  /** Existing ancestor used as the working directory of `git clone`. */
  readonly cwd: string;
  /** The destination existed as an empty directory (cleanup empties it instead of removing). */
  readonly existed: boolean;
}

async function checkDestination(
  ctx: RemoteContext,
  dest: string,
  o?: CallOptions,
): AsyncResult<Destination> {
  const parsed = typeof dest === 'string' ? parseRepoPath(dest) : parseRepoPath('');
  if (!parsed.ok || !ctx.path.isAbsolute(dest) || /[\r\n]/.test(dest)) {
    return err(invalid('destination', 'The clone destination must be an absolute path.'));
  }
  const st = await ctx.fs.stat(dest, o);
  if (!st.ok) return st;
  let existed = false;
  if (st.value !== null) {
    if (st.value.kind !== 'directory') {
      return err(
        engineError('PreconditionFailed', 'destinationExists', 'The destination exists.', {
          reason: 'alreadyExists',
        }),
      );
    }
    const entries = await ctx.fs.readDir(dest, o);
    if (!entries.ok) return entries;
    if (entries.value.length > 0) {
      return err(
        engineError(
          'PreconditionFailed',
          'destinationNotEmpty',
          'The destination is not an empty directory.',
          { reason: 'alreadyExists' },
        ),
      );
    }
    existed = true;
  }
  let cwd = ctx.path.dirname(dest);
  for (;;) {
    if (await ctx.fs.exists(cwd, o)) break;
    const up = ctx.path.dirname(cwd);
    if (up === cwd) break;
    cwd = up;
  }
  return ok({ path: parsed.value, cwd, existed });
}

/** git refused the destination: it appeared (or was filled) after `checkDestination`. */
const destinationTaken =
  /^fatal: destination path '.*' already exists and is not an empty directory/m;

/** Removes what a failed clone left: the destination, or its contents when it pre-existed. */
async function rollback(ctx: RemoteContext, d: Destination): Promise<void> {
  if (!d.existed) {
    const r = await ctx.fs.remove(d.path, { recursive: true });
    if (!r.ok) ctx.logger.warn('remote.clone.cleanupFailed', { code: r.error.code });
    return;
  }
  const entries = await ctx.fs.readDir(d.path);
  if (!entries.ok) return;
  for (const e of entries.value) {
    const r = await ctx.fs.remove(ctx.path.join(d.path, e.name), { recursive: true });
    if (!r.ok) ctx.logger.warn('remote.clone.cleanupFailed', { code: r.error.code });
  }
}

/** Starts `git clone` (see `RemotePort.clone`). */
export function clone(
  ctx: RemoteContext,
  url: string,
  dest: string,
  opts: CloneOptions = {},
  o?: NetworkOptions,
): NetworkOperation<CloneResult> {
  return startOperation(async (control) => {
    const u = checkUrl(url);
    if (!u.ok) return u;
    const env: StrategyEnv = { sparseCone: ctx.deps.installation.capabilities.sparseCone };
    const active = cloneStrategies.filter((s) => s.applies(opts));
    for (const s of active) {
      const v = s.validate(opts, env);
      if (!v.ok) return v;
    }
    let b = ctx.git(null).sub('clone').progress();
    if (opts.origin !== undefined) {
      const name = checkRemoteName(opts.origin);
      if (!name.ok) return name;
      b = b.opt('--origin', name.value);
    }
    if (opts.branch !== undefined) {
      const branch = checkBranchName(opts.branch);
      if (!branch.ok) return branch;
      b = b.opt('--branch', branch.value);
    }
    if (opts.singleBranch === true) b = b.flag('--single-branch');
    if (opts.noTags === true) b = b.flag('--no-tags');
    if (opts.noCheckout === true) b = b.flag('--no-checkout');
    if (opts.recurseSubmodules === true) b = b.flag('--recurse-submodules');
    for (const s of active) b = s.configure(b, opts);
    const needsTransport = active.some((s) => s.kind === 'shallow' || s.kind === 'partial');
    if (needsTransport && isLocalPath(u.value)) b = b.flag('--no-local');
    if (opts.lfsSkipSmudge === true) b = b.env({ GIT_LFS_SKIP_SMUDGE: '1' });

    const signalled: CallOptions = { ...o, signal: control.signal };
    const d = await checkDestination(ctx, dest, signalled);
    if (!d.ok) return d;
    b = b.cwd(d.value.cwd).arg(u.value).arg(d.value.path);

    const r = await runNetwork(ctx, { builder: b, o, control });
    if (!r.ok) {
      // Something else filled the destination between our check and git's own: it is not ours
      // to remove.
      if (!destinationTaken.test(stderrOf(r.error))) await rollback(ctx, d.value);
      return r;
    }
    for (const s of active) {
      if (s.after === undefined) continue;
      const step = await s.after(ctx, d.value.path, opts, signalled);
      if (!step.ok) {
        await rollback(ctx, d.value);
        return err(step.error);
      }
    }
    return ok({ path: d.value.path, kinds: cloneKinds(opts) });
  }, o?.signal);
}
