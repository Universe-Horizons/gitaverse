/**
 * `MaintenanceCli`: commit-graph writing and detection, `gc`. Long-lived readers of the
 * repository (cat-file pools) are disposed first so pack files can be replaced on Windows.
 */
import type { RepositoryInfo } from '@git-averse/domain';
import { commitGraphChunkIds } from '@git-averse/git-cli-exec';
import { AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { MaintenancePort } from '@git-averse/ports';

import { aborted, invalidArgument, type WriteContext } from './internal/context.js';

/** Commit-graph files above this size are not read whole to look for Bloom filter chunks. */
export const maxCommitGraphReadBytes = 256 * 1024 * 1024;

const graphHash = /^[0-9a-f]{40}$|^[0-9a-f]{64}$/;

/** Git CLI implementation of {@link MaintenancePort}. */
export class MaintenanceCli implements MaintenancePort {
  readonly #ctx: WriteContext;

  constructor(ctx: WriteContext) {
    this.#ctx = ctx;
  }

  async #disposePools(repo: RepositoryInfo, o?: CallOptions): AsyncResult<void> {
    const stop = aborted(o);
    if (stop !== undefined) return stop;
    try {
      await this.#ctx.deps.pools.disposeFor(repo);
    } catch (e: unknown) {
      // The registry promises never to reject; should it, git itself reports a pack it cannot
      // replace, so maintenance goes on rather than failing on a bookkeeping error.
      this.#ctx.logger.warn('maintenance.pools.disposeFailed', {
        repo: repo.id,
        code: AppError.is(e) ? e.code : 'Internal',
      });
    }
    return aborted(o) ?? ok(undefined);
  }

  /** Disposes pools, then `git commit-graph write --reachable [--changed-paths]`. */
  async writeCommitGraph(
    repo: RepositoryInfo,
    opts: { readonly changedPaths: boolean },
    o?: CallOptions,
  ): AsyncResult<void> {
    const disposed = await this.#disposePools(repo, o);
    if (!disposed.ok) return disposed;
    let b = this.#ctx
      .git(repo)
      .sub('commit-graph write')
      .flag('--reachable')
      .flag('--no-progress')
      .timeout(Number.POSITIVE_INFINITY);
    if (opts.changedPaths) b = b.flag('--changed-paths');
    return this.#ctx.exec(b, o);
  }

  /**
   * Looks for `objects/info/commit-graph` or the tip of `objects/info/commit-graphs/
   * commit-graph-chain` and for its `BIDX`/`BDAT` chunks (changed-path Bloom filters).
   */
  async hasCommitGraph(
    repo: RepositoryInfo,
    o?: CallOptions,
  ): AsyncResult<{ readonly present: boolean; readonly changedPaths: boolean }> {
    const p = this.#ctx.path;
    const info = p.join(repo.commonDir, 'objects', 'info');
    const chain = p.join(info, 'commit-graphs', 'commit-graph-chain');
    let tip: string | undefined;
    const chainText = await this.#ctx.fs.readText(chain, o);
    if (chainText.ok) {
      const hashes = chainText.value.split(/\r?\n/).filter((l) => graphHash.test(l));
      const last = hashes[hashes.length - 1];
      if (last !== undefined) tip = p.join(info, 'commit-graphs', `graph-${last}.graph`);
    } else if (chainText.error.code !== 'NotFound') {
      return chainText;
    }
    tip ??= p.join(info, 'commit-graph');
    const st = await this.#ctx.fs.stat(tip, o);
    if (!st.ok) return st;
    if (st.value?.kind !== 'file') return ok({ present: false, changedPaths: false });
    if (st.value.size > maxCommitGraphReadBytes) {
      this.#ctx.logger.debug('maintenance.commitGraph.tooLargeToInspect', { size: st.value.size });
      return ok({ present: true, changedPaths: false });
    }
    const bytes = await this.#ctx.fs.readFile(tip, o);
    if (!bytes.ok) return bytes;
    const chunks = commitGraphChunkIds(bytes.value);
    if (!chunks.ok) return ok({ present: false, changedPaths: false });
    return ok({
      present: true,
      changedPaths: chunks.value.includes('BIDX') && chunks.value.includes('BDAT'),
    });
  }

  /** Disposes pools, then `git gc --quiet [--prune=<when>] [--auto]`. */
  async gc(
    repo: RepositoryInfo,
    opts: { readonly prune?: string; readonly auto?: boolean },
    o?: CallOptions,
  ): AsyncResult<void> {
    if (opts.prune !== undefined && (opts.prune === '' || /[\0\r\n]/.test(opts.prune))) {
      return err(invalidArgument('gcPrune', 'Invalid prune expiry.'));
    }
    const disposed = await this.#disposePools(repo, o);
    if (!disposed.ok) return disposed;
    let b = this.#ctx.git(repo).sub('gc').flag('--quiet').timeout(Number.POSITIVE_INFINITY);
    if (opts.prune !== undefined) b = b.opt('--prune', opts.prune);
    if (opts.auto === true) b = b.flag('--auto');
    return this.#ctx.exec(b, o);
  }
}
