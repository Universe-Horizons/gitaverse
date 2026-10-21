/** `CherryPickCli`: `git cherry-pick` of one or more commits (F-089, F-096). */
import { parseOid, type RepositoryInfo, type Revspec } from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import { noEditorEnv } from './bridge.js';
import {
  engineError,
  invalidArgument,
  unmergedRefusal,
  type Refinement,
  type RewriteContext,
} from './internal/context.js';
import { sequenceOutcome } from './rebase.js';
import type { CherryPickOptions, CherryPickPort, SequenceOutcome } from './types.js';

export const cherryPickRules: readonly Refinement[] = [
  unmergedRefusal,
  {
    id: 'cherryPickMergeWithoutMainline',
    pattern: /^error: commit [0-9a-f]+ is a merge but no -m option was given/m,
    code: 'InvalidArgument',
    reason: 'mainlineRequired',
    fallback: 'Picking a merge needs the parent number.',
  },
  {
    id: 'cherryPickMainlineNotMerge',
    pattern: /^error: mainline was specified but commit [0-9a-f]+ is not a merge/m,
    code: 'InvalidArgument',
    reason: 'notAMerge',
    fallback: 'The commit is not a merge.',
  },
];

/**
 * Above this many commits the ids go to git on stdin (`--stdin`) instead of argv: Windows limits
 * a command line to 32 767 characters (git keeps the given order either way).
 */
export const cherryPickArgvLimit = 100;

/** Git CLI implementation of {@link CherryPickPort}. */
export class CherryPickCli implements CherryPickPort {
  readonly #ctx: RewriteContext;

  constructor(ctx: RewriteContext) {
    this.#ctx = ctx;
  }

  /**
   * `git cherry-pick [-n] [-x] [-m <n>] [--allow-empty] [--keep-redundant-commits]
   * --end-of-options <oid>...`, with a no-op editor (`--stdin` with the ids on stdin for more
   * than {@link cherryPickArgvLimit} commits).
   */
  async pick(
    repo: RepositoryInfo,
    opts: CherryPickOptions,
    o?: CallOptions,
  ): AsyncResult<SequenceOutcome> {
    if (!Array.isArray(opts.oids) || opts.oids.length === 0) {
      return err(invalidArgument('cherryPickNothing', 'Choose at least one commit to pick.'));
    }
    for (const oid of opts.oids) {
      if (typeof oid !== 'string' || !parseOid(oid).ok) {
        return err(invalidArgument('cherryPickOid', 'A commit to pick is not an object id.'));
      }
    }
    if (
      opts.mainline !== undefined &&
      (!Number.isSafeInteger(opts.mainline) || opts.mainline < 1)
    ) {
      return err(invalidArgument('cherryPickMainline', 'The parent number must be 1 or more.'));
    }
    if (repo.isBare) {
      return err(engineError('PreconditionFailed', 'bare', 'A bare repository has no worktree.'));
    }
    const before = await this.#ctx.operationState(repo, o);
    if (!before.ok) return before;
    let b = this.#ctx.git(repo).sub('cherry-pick');
    if (opts.noCommit === true) b = b.flag('--no-commit');
    if (opts.recordOrigin === true) b = b.flag('-x');
    if (opts.mainline !== undefined) b = b.opt('-m', String(opts.mainline));
    if (opts.allowEmpty === true) b = b.flag('--allow-empty');
    if (opts.keepRedundant === true) b = b.flag('--keep-redundant-commits');
    b = b.env(noEditorEnv).timeout(Number.POSITIVE_INFINITY);
    if (opts.oids.length > cherryPickArgvLimit) {
      b = b.flag('--stdin').stdin(`${opts.oids.join('\n')}\n`);
    } else {
      // An object id is always a valid revision.
      for (const oid of opts.oids) b = b.rev(oid as string as Revspec);
    }
    const r = await this.#ctx.run(b, o, cherryPickRules);
    const settled = await this.#ctx.settle(repo, r, before.value, o);
    if (!settled.ok) return settled;
    return ok(sequenceOutcome(settled.value));
  }
}
