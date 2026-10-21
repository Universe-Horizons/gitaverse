/**
 * `RebaseCli`: `git rebase` (onto, range, `--root`, `--rebase-merges`, autostash, update-refs)
 * and interactive rebases driven through the {@link SequenceEditorBridge}.
 */
import { parseRefName, parseRevspec, type RepositoryInfo } from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import { noEditorEnv, type BridgeSession } from './bridge.js';
import {
  engineError,
  invalidArgument,
  text,
  unmergedRefusal,
  type Refinement,
  type RewriteContext,
  withoutSignal,
  type Settled,
} from './internal/context.js';
import { chooseCommentChar, renderTodo } from './todo.js';
import type { RebasePort, RebaseStartOptions, SequenceOutcome } from './types.js';

export const rebaseRules: readonly Refinement[] = [
  unmergedRefusal,
  {
    id: 'rebaseDirty',
    pattern:
      /^error: cannot rebase: (?:You have unstaged changes|Your index contains uncommitted changes)/m,
    code: 'UnstagedChanges',
    fallback: 'Commit or stash your changes before rebasing.',
  },
  {
    id: 'rebaseUnknownUpstream',
    pattern: /^fatal: (?:invalid upstream|Does not point to a valid commit|no such branch)/m,
    code: 'UnknownRevision',
    fallback: 'The rebase target does not exist.',
  },
  {
    id: 'rebaseNothingToDo',
    pattern: /^error: nothing to do$/m,
    code: 'InvalidArgument',
    reason: 'emptyTodo',
    fallback: 'The rebase todo has nothing to do.',
  },
  {
    id: 'rebaseTodoInvalid',
    pattern: /^error: (?:invalid line \d+|could not parse|invalid command)/m,
    code: 'InvalidArgument',
    reason: 'invalidTodo',
    fallback: 'git rejected the rebase todo.',
  },
];

const upToDatePattern = /is up to date\.?$/m;
const autostashConflict = /^Applying autostash resulted in conflicts\./m;
const autostashApplied = /^Applied autostash\./m;

/** Settled output → {@link SequenceOutcome} (shared with the sequencer and cherry-pick). */
export function sequenceOutcome(settled: Settled): SequenceOutcome {
  if (settled.kind === 'stopped') return settled.outcome;
  const said = `${settled.output.stderr}\n${text(settled.output.stdout)}`;
  if (upToDatePattern.test(said)) return { status: 'upToDate', head: settled.head };
  const autostash = autostashConflict.test(said)
    ? 'conflicted'
    : autostashApplied.test(said)
      ? 'applied'
      : undefined;
  return {
    status: 'completed',
    head: settled.head,
    ...(autostash === undefined ? {} : { autostash }),
  };
}

function checkRev(value: unknown, what: string): string | undefined {
  if (value === undefined) return undefined;
  if (typeof value !== 'string' || !parseRevspec(value).ok) return what;
  return undefined;
}

/** Git CLI implementation of {@link RebasePort}. */
export class RebaseCli implements RebasePort {
  readonly #ctx: RewriteContext;

  constructor(ctx: RewriteContext) {
    this.#ctx = ctx;
  }

  /**
   * `git rebase [-i] [--onto <onto>] [--root] [--rebase-merges[=rebase-cousins]]
   * [--[no-]autostash] [--update-refs] --end-of-options <upstream|range.from> [<range.to>]`.
   *
   * No editor is ever opened: interactive rebases take the rendered todo and messages from the
   * bridge; everything else runs with a no-op editor. The bridge files are removed once the
   * rebase is no longer in progress.
   */
  async start(
    repo: RepositoryInfo,
    opts: RebaseStartOptions,
    o?: CallOptions,
  ): AsyncResult<SequenceOutcome> {
    const bad =
      checkRev(opts.upstream, 'upstream') ??
      checkRev(opts.onto, 'onto') ??
      checkRev(opts.range?.from, 'range.from');
    if (bad !== undefined) {
      return err(
        invalidArgument('rebaseRevision', 'The rebase {what} is not a valid revision.', {
          what: bad,
        }),
      );
    }
    const root = opts.root === true;
    if (root && (opts.upstream !== undefined || opts.range !== undefined)) {
      return err(
        invalidArgument('rebaseRoot', 'A root rebase takes neither an upstream nor a range.'),
      );
    }
    if (!root && opts.upstream === undefined && opts.range === undefined) {
      return err(invalidArgument('rebaseUpstream', 'A rebase needs an upstream.'));
    }
    if (opts.range !== undefined && opts.onto === undefined && opts.upstream === undefined) {
      return err(invalidArgument('rebaseRangeTarget', 'A range rebase needs a target.'));
    }
    let branch: string | undefined;
    const to = opts.range?.to;
    if (to !== undefined) {
      const ref = typeof to === 'string' ? parseRefName(to) : parseRefName('');
      if (!ref.ok || !ref.value.startsWith('refs/heads/')) {
        return err(
          invalidArgument(
            'rebaseBranch',
            'The branch to rebase must be a full name under refs/heads/.',
          ),
        );
      }
      // `git rebase <upstream> <branch>` wants the short name (a full name would detach HEAD).
      branch = ref.value.slice('refs/heads/'.length);
    }
    if (repo.isBare) {
      return err(engineError('PreconditionFailed', 'bare', 'A bare repository has no worktree.'));
    }

    const before = await this.#ctx.operationState(repo, o);
    if (!before.ok) return before;
    let session: BridgeSession = { env: noEditorEnv };
    if (opts.interactive !== undefined) {
      const rendered = renderTodo(opts.interactive);
      if (!rendered.ok) return rendered;
      const commentChar = chooseCommentChar(rendered.value.messages.values());
      if (!commentChar.ok) return commentChar;
      if (before.value.kind !== 'none') {
        // Never touch the bridge files of an operation that is still in progress.
        return err(
          engineError(
            'OperationInProgress',
            'inProgress',
            'Another git operation is in progress.',
            {
              operation: before.value.kind,
            },
          ),
        );
      }
      const prepared = await this.#ctx.bridge.prepare(repo, rendered.value, commentChar.value, o);
      if (!prepared.ok) return prepared;
      session = prepared.value;
    }

    let b = this.#ctx.git(repo);
    if (session.commentChar !== undefined) b = b.config('core.commentChar', session.commentChar);
    b = b.sub('rebase');
    if (opts.interactive !== undefined) b = b.flag('--interactive');
    const target = opts.range === undefined ? opts.onto : (opts.onto ?? opts.upstream);
    if (target !== undefined) b = b.opt('--onto', target);
    if (root) b = b.flag('--root');
    if (opts.rebaseMerges === true) b = b.flag('--rebase-merges');
    else if (opts.rebaseMerges === 'rebase-cousins') b = b.flag('--rebase-merges=rebase-cousins');
    if (opts.autostash === true) b = b.flag('--autostash');
    else if (opts.autostash === false) b = b.flag('--no-autostash');
    if (opts.updateRefs === true) b = b.flag('--update-refs');
    b = b.env(session.env).timeout(Number.POSITIVE_INFINITY);
    const from = opts.range === undefined ? opts.upstream : opts.range.from;
    if (from !== undefined) b = b.rev(from);
    if (branch !== undefined) b = b.arg(branch);

    const r = await this.#ctx.run(b, o, rebaseRules);
    if (!r.ok && r.error.details['matcher'] === 'rebaseTodoInvalid') {
      // git keeps the rebase open for `--edit-todo`; our todo cannot be edited there, so the
      // rebase is abandoned and the refusal reported.
      await this.#abandon(repo, o);
      return r;
    }
    const settled = await this.#ctx.settle(repo, r, before.value, o);
    if (!settled.ok || settled.value.kind !== 'stopped') {
      if (opts.interactive !== undefined) await this.#ctx.bridge.cleanup(repo);
    }
    if (!settled.ok) return settled;
    return ok(sequenceOutcome(settled.value));
  }

  /** `git rebase --abort` of a rebase git left open after refusing the todo; never fails. */
  async #abandon(repo: RepositoryInfo, o?: CallOptions): Promise<void> {
    const q = withoutSignal(o);
    const op = await this.#ctx.operationState(repo, q);
    if (op.ok && op.value.kind === 'rebase') {
      const r = await this.#ctx.run(
        this.#ctx.git(repo).sub('rebase').flag('--abort').env(noEditorEnv),
        q,
      );
      if (!r.ok) this.#ctx.logger.warn('rewrite.rebase.abandonFailed', { code: r.error.code });
    }
    await this.#ctx.bridge.cleanup(repo);
  }
}
