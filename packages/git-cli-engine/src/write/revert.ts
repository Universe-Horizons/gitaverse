/** `RevertCli`: `git revert --no-edit` of one or more commits (F-063, F-045). */
import type { RepositoryInfo } from '@git-averse/domain';
import { err, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { RevertOptions, RevertPort } from '@git-averse/ports';

import { invalidArgument, oidRev, type Refinement, type WriteContext } from './internal/context.js';

const revertRules: readonly Refinement[] = [
  {
    id: 'revertConflict',
    pattern: /^error: could not revert [0-9a-f]+/m,
    code: 'Conflict',
    fallback: 'The revert stopped with conflicts.',
  },
  {
    id: 'revertMergeWithoutMainline',
    pattern: /^error: commit [0-9a-f]+ is a merge but no -m option was given/m,
    code: 'InvalidArgument',
    reason: 'mainlineRequired',
    fallback: 'Reverting a merge needs the parent number.',
  },
  {
    id: 'revertMainlineNotMerge',
    pattern: /^error: mainline was specified but commit [0-9a-f]+ is not a merge/m,
    code: 'InvalidArgument',
    reason: 'notAMerge',
    fallback: 'The commit is not a merge.',
  },
];

/** Git CLI implementation of {@link RevertPort}. */
export class RevertCli implements RevertPort {
  readonly #ctx: WriteContext;

  constructor(ctx: WriteContext) {
    this.#ctx = ctx;
  }

  /** `git revert --no-edit [-n] [-m <parent>] <oid>...`. */
  async revert(repo: RepositoryInfo, opts: RevertOptions, o?: CallOptions): AsyncResult<void> {
    if (opts.oids.length === 0) {
      return err(invalidArgument('revertNothing', 'Choose at least one commit to revert.'));
    }
    if (
      opts.mainline !== undefined &&
      (!Number.isSafeInteger(opts.mainline) || opts.mainline < 1)
    ) {
      return err(invalidArgument('revertMainline', 'The parent number must be 1 or more.'));
    }
    let b = this.#ctx.git(repo).sub('revert').flag('--no-edit');
    if (opts.noCommit === true) b = b.flag('--no-commit');
    if (opts.mainline !== undefined) b = b.opt('-m', String(opts.mainline));
    for (const oid of opts.oids) b = b.rev(oidRev(oid));
    return this.#ctx.exec(b, o, revertRules);
  }
}
