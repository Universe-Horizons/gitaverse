/**
 * `SequencerCli`: continue, skip and abort of the merge, rebase, cherry-pick or revert in
 * progress, and the in-progress state for the banner (F-087, F-090). The operation is read from
 * git's state files, so an operation started outside the app, or one whose process was killed,
 * is handled the same way.
 */
import { parseOid, type Oid, type RepositoryInfo } from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import { noEditorEnv, type BridgeSession } from './bridge.js';
import {
  engineError,
  unmergedRefusal,
  withoutSignal,
  type Refinement,
  type RewriteContext,
} from './internal/context.js';
import { sequenceOutcome } from './rebase.js';
import type { SequenceOutcome, SequencerPort, SequencerState } from './types.js';

type Verb = '--continue' | '--skip' | '--abort';
type Family = 'rebase' | 'merge' | 'cherry-pick' | 'revert';

const sequencerRules: readonly Refinement[] = [
  unmergedRefusal,
  {
    id: 'sequencerNothing',
    pattern:
      /^(?:fatal|error): (?:No rebase in progress\?|no cherry-pick or revert in progress|There is no merge (?:to abort|in progress))/m,
    code: 'PreconditionFailed',
    reason: 'noOperation',
    fallback: 'No operation is in progress.',
  },
];

/** Todo commands (long and short forms) that `git-rebase-todo` lines start with. */
const todoCommands: ReadonlySet<string> = new Set([
  'pick',
  'p',
  'reword',
  'r',
  'edit',
  'e',
  'squash',
  's',
  'fixup',
  'f',
  'exec',
  'x',
  'break',
  'b',
  'drop',
  'd',
  'label',
  'l',
  'reset',
  't',
  'merge',
  'm',
  'update-ref',
  'u',
]);

/** Number of commands in a `git-rebase-todo` text (comments and blank lines ignored). */
export function countTodoCommands(todo: string): number {
  let n = 0;
  for (const line of todo.split(/\r?\n/)) {
    const word = line.trim().split(/\s+/, 1)[0] ?? '';
    if (todoCommands.has(word)) n++;
  }
  return n;
}

/** The commit id of the last replay line of a `rebase-merge/done` text, if it is a full id. */
export function lastDoneCommit(done: string): Oid | undefined {
  let found: Oid | undefined;
  for (const line of done.split(/\r?\n/)) {
    const words = line.trim().split(/\s+/);
    const cmd = words[0] ?? '';
    if (!todoCommands.has(cmd) || cmd === 'exec' || cmd === 'x') continue;
    const candidate = words[1] === '-C' || words[1] === '-c' ? words[2] : words[1];
    const oid = parseOid(candidate ?? '');
    found = oid.ok ? oid.value : undefined;
  }
  return found;
}

function noOperation(): Result<never> {
  return err(
    engineError('PreconditionFailed', 'noOperation', 'No operation is in progress.', {
      reason: 'noOperation',
    }),
  );
}

/** Git CLI implementation of {@link SequencerPort}. */
export class SequencerCli implements SequencerPort {
  readonly #ctx: RewriteContext;

  constructor(ctx: RewriteContext) {
    this.#ctx = ctx;
  }

  /** The family whose `--continue/--skip/--abort` applies, or `undefined` when none. */
  async #family(repo: RepositoryInfo, o?: CallOptions): AsyncResult<Family | undefined> {
    const op = await this.#ctx.operationState(repo, o);
    if (!op.ok) return op;
    switch (op.value.kind) {
      case 'rebase':
        // `rebase-apply/` also holds a `git am` session, which `git rebase` refuses to touch
        // and `git am` is not an allowed subcommand.
        if (await this.#ctx.fs.exists(this.#ctx.gitDirFile(repo, 'rebase-apply', 'applying'), o)) {
          return err(
            engineError('Unsupported', 'amInProgress', 'A git am session is in progress.', {
              reason: 'amInProgress',
            }),
          );
        }
        return ok('rebase');
      case 'merge':
        return ok('merge');
      case 'cherryPick':
        return ok('cherry-pick');
      case 'revert':
        return ok('revert');
      case 'bisect':
      case 'none':
        return ok(undefined);
    }
  }

  async #run(
    repo: RepositoryInfo,
    family: Family,
    verb: Verb,
    o?: CallOptions,
  ): AsyncResult<SequenceOutcome> {
    let session: BridgeSession = { env: noEditorEnv };
    if (family === 'rebase' && verb !== '--abort') {
      const resumed = await this.#ctx.bridge.resume(repo, o);
      if (!resumed.ok) return resumed;
      session = resumed.value;
    }
    let b = this.#ctx.git(repo);
    if (session.commentChar !== undefined) b = b.config('core.commentChar', session.commentChar);
    b = b.sub(family).flag(verb).env(session.env).timeout(Number.POSITIVE_INFINITY);
    const r = await this.#ctx.run(b, o, sequencerRules);
    const settled = await this.#ctx.settle(repo, r, undefined, o);
    if (family === 'rebase' && (!settled.ok || settled.value.kind !== 'stopped')) {
      const still = await this.#ctx.operationState(repo, withoutSignal(o));
      if (still.ok && still.value.kind === 'none') await this.#ctx.bridge.cleanup(repo);
    }
    if (!settled.ok) return settled;
    return ok(sequenceOutcome(settled.value));
  }

  async state(repo: RepositoryInfo, o?: CallOptions): AsyncResult<SequencerState> {
    const op = await this.#ctx.operationState(repo, o);
    if (!op.ok) return op;
    const conflicts = await this.#ctx.conflicts(repo, undefined, o);
    if (!conflicts.ok) return conflicts;
    if (op.value.kind !== 'rebase') return ok({ operation: op.value, conflicts: conflicts.value });
    let stoppedAt: Oid | undefined;
    let remaining: number | undefined;
    const merge = this.#ctx.gitDirFile(repo, 'rebase-merge');
    const stopped = await this.#ctx.fs.readText(this.#ctx.path.join(merge, 'stopped-sha'), o);
    if (stopped.ok) {
      const oid = parseOid(stopped.value.trim());
      if (oid.ok) stoppedAt = oid.value;
    }
    if (stoppedAt === undefined) {
      const done = await this.#ctx.fs.readText(this.#ctx.path.join(merge, 'done'), o);
      if (done.ok) stoppedAt = lastDoneCommit(done.value);
    }
    const todo = await this.#ctx.fs.readText(this.#ctx.path.join(merge, 'git-rebase-todo'), o);
    if (todo.ok) remaining = countTodoCommands(todo.value);
    return ok({
      operation: op.value,
      conflicts: conflicts.value,
      ...(stoppedAt === undefined ? {} : { stoppedAt }),
      ...(remaining === undefined ? {} : { remaining }),
    });
  }

  /** `git <op> --continue`; refused (nothing runs) while unmerged paths remain. */
  async continue(repo: RepositoryInfo, o?: CallOptions): AsyncResult<SequenceOutcome> {
    const family = await this.#family(repo, o);
    if (!family.ok) return family;
    if (family.value === undefined) return noOperation();
    const conflicts = await this.#ctx.conflicts(repo, undefined, o);
    if (!conflicts.ok) return conflicts;
    if (conflicts.value.length > 0) {
      return err(
        engineError('Conflict', 'unresolvedConflicts', 'Resolve the conflicted files first.', {
          reason: 'unresolvedConflicts',
          paths: conflicts.value.slice(0, 20).map((c) => c.path),
        }),
      );
    }
    return this.#run(repo, family.value, '--continue', o);
  }

  /** `git <op> --skip` (not for a merge). */
  async skip(repo: RepositoryInfo, o?: CallOptions): AsyncResult<SequenceOutcome> {
    const family = await this.#family(repo, o);
    if (!family.ok) return family;
    if (family.value === undefined) return noOperation();
    if (family.value === 'merge') {
      return err(
        engineError('PreconditionFailed', 'skipUnsupported', 'A merge cannot be skipped.', {
          reason: 'skipUnsupported',
        }),
      );
    }
    return this.#run(repo, family.value, '--skip', o);
  }

  /** `git <op> --abort`. */
  async abort(repo: RepositoryInfo, o?: CallOptions): AsyncResult<void> {
    const family = await this.#family(repo, o);
    if (!family.ok) return family;
    if (family.value === undefined) return noOperation();
    const b = this.#ctx
      .git(repo)
      .sub(family.value)
      .flag('--abort')
      .env(noEditorEnv)
      .timeout(Number.POSITIVE_INFINITY);
    const r = await this.#ctx.run(b, o, sequencerRules);
    if (family.value === 'rebase') {
      const still = await this.#ctx.operationState(repo, withoutSignal(o));
      if (still.ok && still.value.kind === 'none') await this.#ctx.bridge.cleanup(repo);
    }
    return r.ok ? ok(undefined) : r;
  }
}
