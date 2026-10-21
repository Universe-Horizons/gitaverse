/**
 * `pull` (F-075): fetch the upstream's remote, then integrate the upstream into the checked-out
 * branch with the selected strategy (fast-forward only, merge, rebase with autostash).
 *
 * Fast-forwards use `reset --keep` (moves the branch and updates the files that differ, keeps
 * local changes, refuses with `WouldOverwrite` when one would be lost), so they need no merge
 * port; merges and rebases of diverged histories use the injected merge/rebase ports.
 *
 * Undo (custom, compare-and-swap): HEAD must be on the branch at the pulled commit; it moves
 * back with `reset --keep` (local changes survive) and the fetched refs move back. Redo does
 * the reverse. A pull that stopped on conflicts is undone only once the merge/rebase is
 * finished or aborted (the pipeline refuses while it is in progress) and HEAD is back where the
 * pull started; then only the fetched refs move back.
 */
import { z } from 'zod';

import { parseRevspec, type Oid, type Revspec } from '@git-averse/domain';
import { ok, type AsyncResult, type Result } from '@git-averse/kernel';

import type { CommandContext } from '../../commands/index.js';
import { replayRefChanges } from '../internal/ref-changes.js';
import {
  branchRefSchema,
  branchShortName,
  readConfig,
  readHead,
  refNameSchema,
  remoteFail,
  remoteNameSchema,
  undoConflict,
} from '../internal/support.js';
import type { PullIntegrationOutcome, RefChange } from '../ports.js';
import { selectPullStrategy, type PullStrategy } from '../strategy.js';
import { pullModes, type PullParams, type PullResult, type PullStatus } from '../types.js';

import { signalled, type RemoteHandler, type RemoteHandlerDeps } from './handler.js';
import { networkStep, publicChanges } from './network-step.js';

const schema = z.object({
  mode: z.enum(pullModes).default('auto'),
  autostash: z.boolean().default(true),
  branch: branchRefSchema,
  remote: z.union([z.literal('.'), remoteNameSchema]),
  upstream: refNameSchema,
});

function revspec(s: string): Result<Revspec> {
  const r = parseRevspec(s);
  return r.ok
    ? r
    : remoteFail('InvalidArgument', 'invalidRevision', 'Invalid revision.', { rev: s });
}

/** HEAD's commit when it is `branch`; `PreconditionFailed` otherwise. */
async function headOn(ctx: CommandContext, branch: string): AsyncResult<Oid> {
  const h = await readHead({ session: ctx.session, engine: ctx.engine, signal: ctx.signal });
  if (!h.ok) return h;
  if (h.value.kind === 'detached') {
    return remoteFail(
      'DetachedHead',
      'pull.detached',
      'HEAD is detached; check out a branch to pull.',
    );
  }
  if (h.value.ref !== branch) {
    return remoteFail(
      'PreconditionFailed',
      'pull.headMoved',
      'Another branch is checked out now.',
      {
        reason: 'headMoved',
        branch,
      },
    );
  }
  if (h.value.kind === 'unborn' || h.value.oid === undefined) {
    return remoteFail('PreconditionFailed', 'pull.unborn', 'The branch has no commits yet.', {
      reason: 'unbornBranch',
    });
  }
  return ok(h.value.oid);
}

async function resetKeep(ctx: CommandContext, target: Oid): AsyncResult<void> {
  const rev = revspec(target);
  if (!rev.ok) return rev;
  return ctx.engine.reset.reset(ctx.session.info, { target: rev.value, mode: 'keep' });
}

async function strategyFor(ctx: CommandContext, p: PullParams): AsyncResult<PullStrategy> {
  const scope = { session: ctx.session, engine: ctx.engine, signal: ctx.signal };
  const branchRebase = await readConfig(scope, `branch.${branchShortName(p.branch)}.rebase`);
  if (!branchRebase.ok) return branchRebase;
  const pullRebase = await readConfig(scope, 'pull.rebase');
  if (!pullRebase.ok) return pullRebase;
  const pullFf = await readConfig(scope, 'pull.ff');
  if (!pullFf.ok) return pullFf;
  return selectPullStrategy(p.mode, {
    branchRebase: branchRebase.value,
    pullRebase: pullRebase.value,
    pullFf: pullFf.value,
  });
}

function statusOf(kind: 'merge' | 'rebase', o: PullIntegrationOutcome): PullStatus {
  switch (o.status) {
    case 'stopped':
      return 'conflicts';
    case 'upToDate':
      return 'upToDate';
    case 'fastForward':
      return 'fastForward';
    default:
      return kind === 'merge' ? 'merged' : 'rebased';
  }
}

function unsupported(kind: 'merge' | 'rebase'): Result<never> {
  return remoteFail(
    'Unsupported',
    'pull.integrationUnavailable',
    'This pull needs a {kind}, which the repository engine cannot do yet.',
    { kind, reason: 'divergedNeedsIntegration' },
  );
}

/** The `pull` handler. */
export function pullHandler(deps: RemoteHandlerDeps): RemoteHandler<'pull'> {
  const integrate = async (
    ctx: CommandContext,
    p: PullParams,
    strategy: PullStrategy,
    before: Oid,
    up: Oid,
  ): AsyncResult<{ status: PullStatus; outcome?: PullIntegrationOutcome }> => {
    const info = ctx.session.info;
    const o = signalled(ctx);
    if (before === up) return ok({ status: 'upToDate' });
    const upRev = revspec(up);
    if (!upRev.ok) return upRev;
    const beforeRev = revspec(before);
    if (!beforeRev.ok) return beforeRev;
    const upToDate = await ctx.engine.log.isAncestor(info, upRev.value, beforeRev.value, o);
    if (!upToDate.ok) return upToDate;
    if (upToDate.value) return ok({ status: 'upToDate' });
    const canFf = await ctx.engine.log.isAncestor(info, beforeRev.value, upRev.value, o);
    if (!canFf.ok) return canFf;
    if (canFf.value && strategy.ff !== 'no') {
      const moved = await resetKeep(ctx, up);
      return moved.ok ? ok({ status: 'fastForward' }) : moved;
    }
    const source = revspec(p.upstream);
    if (!source.ok) return source;
    switch (strategy.kind) {
      case 'ffOnly':
        return remoteFail(
          'NonFastForward',
          'pull.diverged',
          'The branch and its upstream have diverged; a fast-forward is not possible.',
          { reason: 'diverged', branch: p.branch, upstream: p.upstream },
        );
      case 'merge': {
        if (deps.merge === undefined) return unsupported('merge');
        const merged = await deps.merge.merge(info, { source: source.value, ff: strategy.ff }, o);
        return merged.ok
          ? ok({ status: statusOf('merge', merged.value), outcome: merged.value })
          : merged;
      }
      case 'rebase': {
        if (deps.rebase === undefined) return unsupported('rebase');
        const rebased = await deps.rebase.start(
          info,
          {
            upstream: source.value,
            autostash: p.autostash,
            ...(strategy.rebaseMerges ? { rebaseMerges: true } : {}),
          },
          o,
        );
        return rebased.ok
          ? ok({ status: statusOf('rebase', rebased.value), outcome: rebased.value })
          : rebased;
      }
    }
  };

  return {
    type: 'pull',
    kind: 'network',
    undoable: true,
    cancellable: 'kill',
    schema,
    describe: (p) => ({
      key: 'remote.cmd.pull',
      fallback: 'Pull {branch}',
      params: { branch: branchShortName(p.branch) },
    }),
    touches: () => ['refs', 'head', 'index', 'worktree', 'opState'],
    refsTouched: () => 'head',
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const head = await headOn(ctx, p.branch);
      return head.ok ? ok([]) : head;
    },
    async execute(ctx, p) {
      const info = ctx.session.info;
      let fetched: readonly RefChange[] = [];
      if (p.remote !== '.') {
        const f = await networkStep(deps, ctx, 'pull', (o) =>
          deps.remote.fetch(info, { remotes: [p.remote] }, o),
        );
        if (!f.ok) return f;
        fetched = publicChanges(f.value.updates);
      }
      const strategy = await strategyFor(ctx, p);
      if (!strategy.ok) return strategy;
      const before = await headOn(ctx, p.branch);
      if (!before.ok) return before;
      const upRev = revspec(p.upstream);
      if (!upRev.ok) return upRev;
      const up = await ctx.engine.log.revParse(info, upRev.value, signalled(ctx));
      if (!up.ok) {
        return up.error.code === 'UnknownRevision' || up.error.code === 'NotFound'
          ? remoteFail('NotFound', 'pull.upstreamGone', 'The upstream branch no longer exists.', {
              reason: 'upstreamGone',
              upstream: p.upstream,
            })
          : up;
      }
      const done = await integrate(ctx, p, strategy.value, before.value, up.value);
      if (!done.ok) return done;
      const after = await readHead({ session: ctx.session, engine: ctx.engine });
      if (!after.ok) return after;
      const outcome = done.value.outcome;
      return ok({
        branch: p.branch,
        upstream: p.upstream,
        strategy: strategy.value.kind,
        status: done.value.status,
        before: before.value,
        after: after.value.oid ?? before.value,
        fetched,
        conflicts: done.value.status === 'conflicts' ? (outcome?.conflicts?.length ?? 0) : 0,
        ...(outcome?.autostash === undefined ? {} : { autostash: outcome.autostash }),
      } satisfies PullResult);
    },
    async undo(ctx, p, _snap, result) {
      const head = await readHead({ session: ctx.session, engine: ctx.engine });
      if (!head.ok) return head;
      const on = head.value.kind === 'branch' && head.value.ref === p.branch;
      const moved = result.status !== 'conflicts' && result.after !== result.before;
      if (!on || (head.value.oid !== result.after && head.value.oid !== result.before)) {
        return undoConflict('head', { expected: result.after, actual: head.value.oid ?? '-' });
      }
      if (result.status === 'conflicts' && head.value.oid !== result.before) {
        return undoConflict('head', { expected: result.before, actual: head.value.oid ?? '-' });
      }
      const resetDone = moved && head.value.oid === result.after;
      if (resetDone) {
        const r = await resetKeep(ctx, result.before);
        if (!r.ok) return r;
      }
      const refs = await replayRefChanges(ctx, result.fetched, 'back', 'undo: pull');
      if (!refs.ok) {
        // Put HEAD back so the entry stays consistent and can be undone later.
        if (resetDone) {
          const back = await resetKeep(ctx, result.after);
          if (!back.ok) ctx.logger.error('pull undo rollback failed', { code: back.error.code });
        }
        return refs;
      }
      return ok(undefined);
    },
    async redo(ctx, p, _snap, result) {
      const head = await readHead({ session: ctx.session, engine: ctx.engine });
      if (!head.ok) return head;
      const on = head.value.kind === 'branch' && head.value.ref === p.branch;
      if (!on || head.value.oid !== result.before) {
        return undoConflict('head', { expected: result.before, actual: head.value.oid ?? '-' });
      }
      const refs = await replayRefChanges(ctx, result.fetched, 'forward', 'redo: pull');
      if (!refs.ok) return refs;
      if (result.status !== 'conflicts' && result.after !== result.before) {
        const r = await resetKeep(ctx, result.after);
        if (!r.ok) {
          const back = await replayRefChanges(ctx, result.fetched, 'back', 'redo: pull rollback');
          if (!back.ok) ctx.logger.error('pull redo rollback failed', { code: back.error.code });
          return r;
        }
      }
      return ok(result);
    },
  };
}
