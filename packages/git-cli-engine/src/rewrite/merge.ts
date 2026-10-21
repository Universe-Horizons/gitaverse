/** `MergeCli`: `git merge` (ff / no-ff / squash) and the `merge-tree --write-tree` preview. */
import type { RepositoryInfo, Revspec } from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import { noEditorEnv } from './bridge.js';
import {
  engineError,
  invalidArgument,
  text,
  unmergedRefusal,
  type Refinement,
  type RewriteContext,
} from './internal/context.js';
import { parseMergeTree } from './parse.js';
import type { MergeOptions, MergeOutcome, MergePort, MergePreview } from './types.js';

const mergeRules: readonly Refinement[] = [
  unmergedRefusal,
  {
    id: 'mergeUnknownSource',
    pattern: /^merge: [^\n]* - not something we can merge/m,
    code: 'UnknownRevision',
    fallback: 'There is nothing with that name to merge.',
    from: ['GitFailed', 'UnknownRevision'],
  },
  {
    id: 'mergeUnborn',
    pattern: /^fatal: Squash commit into empty head not supported yet/m,
    code: 'PreconditionFailed',
    reason: 'unbornBranch',
    fallback: 'The current branch has no commits yet.',
  },
];

const previewRules: readonly Refinement[] = [
  {
    id: 'mergeTreeUnknown',
    pattern:
      /^fatal: (?:could not parse as tree|bad revision|[^\n]* - not something we can merge)/m,
    code: 'UnknownRevision',
    fallback: 'A revision of the preview does not exist.',
  },
];

const fastForwardPattern = /^Fast-forward$/m;
const upToDatePattern = /^Already up[ -]to[ -]date/m;

/** Git CLI implementation of {@link MergePort}. */
export class MergeCli implements MergePort {
  readonly #ctx: RewriteContext;
  #counter = 0;

  constructor(ctx: RewriteContext) {
    this.#ctx = ctx;
  }

  /**
   * `git merge --no-edit [--ff|--ff-only|--no-ff] [--squash] [-F <file> --cleanup=whitespace]
   * --end-of-options <source>`. The message travels through a temporary file under the git
   * directory (removed afterwards), never in argv; no editor is ever opened.
   */
  async merge(
    repo: RepositoryInfo,
    opts: MergeOptions,
    o?: CallOptions,
  ): AsyncResult<MergeOutcome> {
    const ffFlag = { auto: '--ff', only: '--ff-only', no: '--no-ff' } as const;
    // `as` free guard against an untyped caller passing another string.
    const flag = (ffFlag as Record<string, (typeof ffFlag)[keyof typeof ffFlag] | undefined>)[
      opts.ff
    ];
    if (flag === undefined) {
      return err(invalidArgument('mergeFf', 'Unknown fast-forward mode.'));
    }
    if (opts.squash === true && opts.ff === 'no') {
      return err(invalidArgument('mergeSquashNoFf', 'A squash merge never creates a commit.'));
    }
    if (opts.squash === true && opts.message !== undefined) {
      return err(
        invalidArgument('mergeSquashMessage', 'A squash merge commits nothing to give a message.'),
      );
    }
    if (opts.message !== undefined && (opts.message.trim() === '' || opts.message.includes('\0'))) {
      return err(invalidArgument('mergeMessage', 'The merge message is empty or invalid.'));
    }
    if (repo.isBare) {
      return err(engineError('PreconditionFailed', 'bare', 'A bare repository has no worktree.'));
    }
    const before = await this.#ctx.operationState(repo, o);
    if (!before.ok) return before;

    let b = this.#ctx.git(repo).sub('merge').flag('--no-edit').flag(flag);
    if (opts.squash === true) b = b.flag('--squash');
    if (opts.allowUnrelatedHistories === true) b = b.flag('--allow-unrelated-histories');
    if (opts.noVerify === true) b = b.flag('--no-verify');
    b = b.env(noEditorEnv).timeout(Number.POSITIVE_INFINITY);
    let messageFile: string | undefined;
    if (opts.message !== undefined) {
      // `git merge -F -` does not read stdin (git 2.43); the message goes through a file under
      // the git directory, never through argv.
      const dir = this.#ctx.gitDirFile(repo, 'git-averse');
      messageFile = this.#ctx.path.join(dir, `merge-msg-${String(++this.#counter)}`);
      const made = await this.#ctx.fs.mkdirp(dir, o);
      if (!made.ok) return made;
      const written = await this.#ctx.fs.writeFileAtomic(messageFile, opts.message, o);
      if (!written.ok) return written;
      b = b.opt('-F', messageFile).flag('--cleanup=whitespace');
    }
    b = b.rev(opts.source);
    const r = await this.#ctx.run(b, o, mergeRules);
    if (messageFile !== undefined) {
      const rm = await this.#ctx.fs.remove(messageFile, { recursive: false });
      if (!rm.ok)
        this.#ctx.logger.warn('rewrite.merge.messageCleanupFailed', { code: rm.error.code });
    }
    const settled = await this.#ctx.settle(repo, r, before.value, o);
    if (!settled.ok) return settled;
    if (settled.value.kind === 'stopped') return ok(settled.value.outcome);
    const { output, head } = settled.value;
    const said = text(output.stdout);
    if (upToDatePattern.test(said)) return ok({ status: 'upToDate', head });
    if (opts.squash === true) return ok({ status: 'squashed', head });
    if (fastForwardPattern.test(said)) return ok({ status: 'fastForward', head });
    return ok({ status: 'merged', head });
  }

  /**
   * `git merge-tree --write-tree -z [--merge-base=<base>] --end-of-options <ours> <theirs>`
   * (exit 1 = conflicts). Read-only for refs, index and worktree; cancellation kills it.
   */
  async preview(
    repo: RepositoryInfo,
    base: Revspec | null,
    ours: Revspec,
    theirs: Revspec,
    o?: CallOptions,
  ): AsyncResult<MergePreview> {
    let b = this.#ctx.git(repo).sub('merge-tree').flag('--write-tree').flag('-z');
    if (base !== null) {
      const v = this.#ctx.deps.installation.version;
      if (v.major < 2 || (v.major === 2 && v.minor < 40)) {
        return err(
          engineError(
            'Unsupported',
            'mergeBaseOption',
            'Choosing the merge base needs git 2.40 or later.',
            { gitVersion: v.raw },
          ),
        );
      }
      if (typeof base !== 'string' || base === '' || base.startsWith('-')) {
        return err(invalidArgument('mergeBase', 'The merge base is not a valid revision.'));
      }
      b = b.opt('--merge-base', base);
    }
    b = b.readOnly().expectExit(0, 1).rev(ours).rev(theirs);
    const r = await this.#ctx.run(b, o, previewRules);
    if (!r.ok) return r;
    const parsed = parseMergeTree(r.value.stdout);
    if (!parsed.ok) return parsed;
    return ok({
      tree: parsed.value.tree,
      clean: r.value.exitCode === 0,
      conflicts: parsed.value.conflicts,
      messages: parsed.value.messages,
    });
  }
}
