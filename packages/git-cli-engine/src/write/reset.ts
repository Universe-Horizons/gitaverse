/** `ResetCli`: `git reset` with one Strategy per mode (F-062). */
import type { RepositoryInfo } from '@git-averse/domain';
import { err, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { ResetMode, ResetOptions, ResetPort } from '@git-averse/ports';

import { invalidArgument, type Refinement, type WriteContext } from './internal/context.js';

/** What one reset mode passes to git and whether it may be limited to paths (Strategy). */
interface ResetStrategy {
  readonly flag: '--soft' | '--mixed' | '--hard' | '--keep';
  /** Only `mixed` resets index entries of paths (`git reset <rev> -- paths`). */
  readonly allowsPaths: boolean;
}

/** The reset strategies, one per {@link ResetMode}. */
export const resetStrategies: Readonly<Record<ResetMode, ResetStrategy>> = {
  soft: { flag: '--soft', allowsPaths: false },
  mixed: { flag: '--mixed', allowsPaths: true },
  hard: { flag: '--hard', allowsPaths: false },
  keep: { flag: '--keep', allowsPaths: false },
};

const resetRules: readonly Refinement[] = [
  {
    id: 'resetUnknownRevision',
    pattern: /^fatal: Failed to resolve '[^']*' as a valid revision/m,
    code: 'UnknownRevision',
    fallback: 'The target revision does not exist.',
  },
  {
    id: 'resetKeepOverwrite',
    pattern: /^error: Entry '[^']*' (?:not uptodate\. Cannot merge|would be overwritten by merge)/m,
    code: 'WouldOverwrite',
    fallback: 'Local changes would be overwritten by the reset.',
  },
];

/** Git CLI implementation of {@link ResetPort}. */
export class ResetCli implements ResetPort {
  readonly #ctx: WriteContext;

  constructor(ctx: WriteContext) {
    this.#ctx = ctx;
  }

  /**
   * `git reset -q --<mode> <target> --`, or `git reset -q <target> -- paths` for `mixed` with
   * paths (git deprecates `--mixed` together with paths).
   */
  async reset(repo: RepositoryInfo, opts: ResetOptions, o?: CallOptions): AsyncResult<void> {
    const strategy = resetStrategies[opts.mode];
    // `as` free guard: an unknown mode string from an untyped caller.
    if ((strategy as ResetStrategy | undefined) === undefined) {
      return err(invalidArgument('resetMode', 'Unknown reset mode.'));
    }
    const withPaths = opts.paths !== undefined && opts.paths.length > 0;
    if (withPaths && !strategy.allowsPaths) {
      return err(invalidArgument('resetPaths', 'Only a mixed reset can be limited to paths.'));
    }
    let b = this.#ctx.git(repo).sub('reset').flag('-q');
    if (!withPaths) b = b.flag(strategy.flag);
    b = b.rev(opts.target).pathspecs(withPaths ? (opts.paths ?? []) : []);
    return this.#ctx.exec(b, o, resetRules);
  }
}
