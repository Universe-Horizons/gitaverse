/**
 * `RebaseService` (F-087, F-088, F-095, F-100) and `CherryPickService` (F-089, F-096): plans,
 * plain and interactive rebases, reword/drop from the graph, single and multi cherry-picks.
 */
import { parseOid, parseRevspec, type CommitSummary, type Oid } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import type { CommandResult, RunOptions } from '../../commands/index.js';
import type { RepositorySession } from '../../session/index.js';
import { maxRangeCommits, rangeCommits, rangeTooLarge } from '../internal/history.js';
import { rev, rewriteFail } from '../internal/support.js';
import { RebasePlan } from '../plan.js';
import type { RebaseParams, RebaseRange, RewriteOutcome } from '../types.js';

import { RewriteFacade } from './facade.js';

/** Options of a rebase run. */
export interface RebaseRunOptions extends RunOptions {
  /** Overrides the plan's range (required when the plan has none). */
  readonly range?: RebaseRange;
  /** `--rebase-merges` (`rebase-cousins` for the cousins mode). */
  readonly rebaseMerges?: boolean | 'rebase-cousins';
  /** `true`/`false`: `--[no-]autostash`; absent: the repository's `rebase.autoStash`. */
  readonly autostash?: boolean;
  /** `--update-refs`: also move branches that point into the rebased commits. */
  readonly updateRefs?: boolean;
}

/** Options of {@link RebaseService.plan}. */
export interface RebasePlanOptions extends CallOptions {
  /** Most commits accepted (default 10 000); more is `InvalidArgument`. */
  readonly limit?: number;
}

/** The revision range a plan replays (`<base>..<tip>`, or `<tip>` for a root rebase). */
function rangeRevision(range: RebaseRange): Result<string> {
  const tip = range.to ?? 'HEAD';
  if (range.root === true) return ok(tip);
  const base = range.from ?? range.upstream;
  if (base === undefined) {
    return rewriteFail(
      'InvalidArgument',
      'rebase.noBase',
      'The range needs an upstream, a start or the root.',
    );
  }
  return ok(`${base}..${tip}`);
}

function paramsOf(plan: RebasePlan, range: RebaseRange, o: RebaseRunOptions): RebaseParams {
  return {
    ...(range.upstream === undefined ? {} : { upstream: range.upstream }),
    ...(range.onto === undefined ? {} : { onto: range.onto }),
    ...(range.from === undefined ? {} : { from: range.from }),
    ...(range.to === undefined ? {} : { to: range.to }),
    root: range.root === true,
    ...(plan.isPlain ? {} : { plan: plan.entries }),
    rebaseMerges: o.rebaseMerges ?? false,
    ...(o.autostash === undefined ? {} : { autostash: o.autostash }),
    updateRefs: o.updateRefs ?? false,
  };
}

/** Rebasing branches: plain, interactive (plans) and the graph shortcuts. */
export class RebaseService extends RewriteFacade {
  /**
   * The plan of a plain rebase of `range`: one `pick` per commit, oldest first (merges are left
   * out, as `git rebase` does without `--rebase-merges`). Edit it and pass it to {@link run}.
   *
   * @returns Err with `InvalidArgument` for a range without a base or above the limit,
   * `UnknownRevision`, `Cancelled`.
   */
  async plan(
    session: RepositorySession,
    range: RebaseRange,
    o: RebasePlanOptions = {},
  ): AsyncResult<RebasePlan> {
    const revision = rangeRevision(range);
    if (!revision.ok) return revision;
    const parsed = parseRevspec(revision.value);
    if (!parsed.ok) return parsed;
    const limit = Math.max(1, Math.min(o.limit ?? maxRangeCommits, maxRangeCommits));
    const read = await rangeCommits(session.engine.log, session.info, parsed.value, limit, o);
    if (!read.ok) return read;
    if (read.value.truncated) return rangeTooLarge(limit);
    const commits = read.value.commits.filter((c) => c.parents.length <= 1);
    return ok(RebasePlan.fromCommits(commits, range));
  }

  /**
   * Runs `plan` (validated first): a plain rebase when it is unchanged, else an interactive one
   * with exactly its todo. The result says whether it completed or stopped (continue, skip or
   * abort through `OperationStateService`).
   */
  run(session: RepositorySession, plan: RebasePlan, o: RebaseRunOptions = {}) {
    const valid = plan.validate();
    const range = o.range ?? plan.range;
    const checked: Result<RebaseRange> = !valid.ok
      ? valid
      : range === undefined
        ? rewriteFail(
            'InvalidArgument',
            'rebase.noRange',
            'The plan does not say what to rebase onto.',
          )
        : ok(range);
    return this.commandWith(checked, session, 'rebase', (r) => paramsOf(plan, r, o), o);
  }

  /** A plain rebase of `range` (F-087; a range or "onto this commit": F-100). */
  rebase(session: RepositorySession, range: RebaseRange, o: Omit<RebaseRunOptions, 'range'> = {}) {
    const checked = rangeRevision(range);
    return this.commandWith(
      checked,
      session,
      'rebase',
      () => ({
        ...(range.upstream === undefined ? {} : { upstream: range.upstream }),
        ...(range.onto === undefined ? {} : { onto: range.onto }),
        ...(range.from === undefined ? {} : { from: range.from }),
        ...(range.to === undefined ? {} : { to: range.to }),
        root: range.root === true,
        rebaseMerges: o.rebaseMerges ?? false,
        ...(o.autostash === undefined ? {} : { autostash: o.autostash }),
        updateRefs: o.updateRefs ?? false,
      }),
      o,
    );
  }

  /**
   * Rewords commit `oid` of HEAD's history (F-095): its descendants are replayed. Refused
   * (`PreconditionFailed`) when `oid` is not an ancestor of HEAD or merges lie in between.
   */
  async reword(
    session: RepositorySession,
    oid: string,
    message: string,
    o: RebaseRunOptions = {},
  ): AsyncResult<CommandResult<RewriteOutcome>> {
    const plan = await this.#graphPlan(session, [oid], o);
    if (!plan.ok) return plan;
    const target = plan.value.targets[0];
    const index = plan.value.plan.entries.findIndex((e) => 'oid' in e && e.oid === target);
    const edited = plan.value.plan.reword(index, message);
    if (!edited.ok) return edited;
    return this.run(session, edited.value, o);
  }

  /** Drops commits of HEAD's history (F-095); their descendants are replayed. */
  async drop(
    session: RepositorySession,
    oids: readonly string[],
    o: RebaseRunOptions = {},
  ): AsyncResult<CommandResult<RewriteOutcome>> {
    const plan = await this.#graphPlan(session, oids, o);
    if (!plan.ok) return plan;
    let edited = plan.value.plan;
    for (const target of plan.value.targets) {
      const index = edited.entries.findIndex((e) => 'oid' in e && e.oid === target);
      const r = edited.drop(index);
      if (!r.ok) return r;
      edited = r.value;
    }
    return this.run(session, edited, o);
  }

  /** Continues the rebase in progress. */
  continue(session: RepositorySession, o?: RunOptions) {
    return this.command(session, 'rewrite.continue', { expect: 'rebase' }, o);
  }

  /** Skips the commit the rebase stopped at. */
  skip(session: RepositorySession, o?: RunOptions) {
    return this.command(session, 'rewrite.skip', { expect: 'rebase' }, o);
  }

  /** Aborts the rebase in progress (the branch returns to where it was). */
  abort(session: RepositorySession, o?: RunOptions) {
    return this.command(session, 'rewrite.abort', { expect: 'rebase' }, o);
  }

  /**
   * The plan from the parent of the oldest of `oids` to HEAD, for edits from the graph.
   */
  async #graphPlan(
    session: RepositorySession,
    oids: readonly string[],
    o: CallOptions,
  ): AsyncResult<{ readonly plan: RebasePlan; readonly targets: readonly Oid[] }> {
    if (oids.length === 0) {
      return rewriteFail('InvalidArgument', 'rebase.noCommits', 'No commit was selected.');
    }
    const repo = session.info;
    const log = session.engine.log;
    const targets: Oid[] = [];
    for (const s of oids) {
      const parsed = parseOid(s);
      if (!parsed.ok) return parsed;
      targets.push(parsed.value);
    }
    const head = parseRevspec('HEAD');
    if (!head.ok) return head;
    const commits = await log.commits(repo, targets, o);
    if (!commits.ok) return commits;
    for (const c of commits.value) {
      if (c.parents.length > 1) {
        return rewriteFail(
          'PreconditionFailed',
          'rebase.mergeSelected',
          'A merge commit cannot be edited this way.',
          { oid: c.oid },
        );
      }
      const contained = await log.isAncestor(repo, rev(c.oid), head.value, o);
      if (!contained.ok) return contained;
      if (!contained.value) {
        return rewriteFail(
          'PreconditionFailed',
          'rebase.notInHistory',
          'The commit is not in the history of HEAD.',
          { oid: c.oid },
        );
      }
    }
    const oldest = await this.#oldest(session, commits.value, o);
    if (!oldest.ok) return oldest;
    const parent = oldest.value.parents[0];
    const range: RebaseRange = parent === undefined ? { root: true } : { upstream: parent };
    const revision = rangeRevision(range);
    if (!revision.ok) return revision;
    const parsed = parseRevspec(revision.value);
    if (!parsed.ok) return parsed;
    const read = await rangeCommits(log, repo, parsed.value, maxRangeCommits, o);
    if (!read.ok) return read;
    if (read.value.truncated) return rangeTooLarge(maxRangeCommits);
    const merge = read.value.commits.find((c) => c.parents.length > 1);
    if (merge !== undefined) {
      return rewriteFail(
        'PreconditionFailed',
        'rebase.mergesInRange',
        'Merges lie between the commit and HEAD.',
        { oid: merge.oid },
      );
    }
    const inRange = new Set(read.value.commits.map((c) => c.oid));
    const missing = targets.find((t) => !inRange.has(t));
    if (missing !== undefined) {
      return rewriteFail(
        'PreconditionFailed',
        'rebase.notInHistory',
        'The commit is not in the history of HEAD.',
        { oid: missing },
      );
    }
    return ok({ plan: RebasePlan.fromCommits(read.value.commits, range), targets });
  }

  /** The commit of `commits` every other one descends from (by ancestry checks). */
  async #oldest(
    session: RepositorySession,
    commits: readonly { readonly oid: Oid; readonly parents: readonly Oid[] }[],
    o: CallOptions,
  ): AsyncResult<{ readonly oid: Oid; readonly parents: readonly Oid[] }> {
    let oldest = commits[0];
    if (oldest === undefined) {
      return rewriteFail('InvalidArgument', 'rebase.noCommits', 'No commit was selected.');
    }
    for (const c of commits.slice(1)) {
      const r = await session.engine.log.isAncestor(session.info, rev(c.oid), rev(oldest.oid), o);
      if (!r.ok) return r;
      if (r.value) oldest = c;
    }
    return ok(oldest);
  }
}

/** Options of {@link CherryPickService.pick}. */
export interface CherryPickRequest extends RunOptions {
  /** Parent number (1-based) when picking a merge. */
  readonly mainline?: number;
  /** Apply to index and worktree only. */
  readonly noCommit?: boolean;
  /** Append "(cherry picked from commit …)". */
  readonly recordOrigin?: boolean;
  readonly allowEmpty?: boolean;
  readonly keepRedundant?: boolean;
}

/** Cherry-picking commits onto HEAD. */
export class CherryPickService extends RewriteFacade {
  /** Applies one commit or several, in order (F-089). */
  pick(session: RepositorySession, oids: string | readonly string[], o: CherryPickRequest = {}) {
    const list = typeof oids === 'string' ? [oids] : [...oids];
    return this.command(
      session,
      'cherryPick',
      {
        oids: list,
        ...(o.mainline === undefined ? {} : { mainline: o.mainline }),
        noCommit: o.noCommit ?? false,
        recordOrigin: o.recordOrigin ?? false,
        allowEmpty: o.allowEmpty ?? false,
        keepRedundant: o.keepRedundant ?? false,
      },
      o,
    );
  }

  /**
   * A plan that picks `oids` onto HEAD in the order given (F-096): reorder, squash, reword or
   * drop its entries, then {@link runPlan}.
   */
  async plan(
    session: RepositorySession,
    oids: readonly string[],
    o?: CallOptions,
  ): AsyncResult<RebasePlan> {
    if (oids.length === 0) {
      return rewriteFail('InvalidArgument', 'cherryPick.noCommits', 'No commit was selected.');
    }
    const parsed: Oid[] = [];
    for (const s of oids) {
      const r = parseOid(s);
      if (!r.ok) return r;
      parsed.push(r.value);
    }
    const commits = await session.engine.log.commits(session.info, parsed, o);
    if (!commits.ok) return commits;
    const summaries: Pick<CommitSummary, 'oid' | 'subject'>[] = commits.value.map((c) => ({
      oid: c.oid,
      subject: c.subject,
    }));
    return ok(RebasePlan.fromCommits(summaries, { upstream: 'HEAD' }));
  }

  /**
   * Runs a cherry-pick plan as an interactive rebase onto HEAD (the todo replaces git's empty
   * one), so squash, reword and reordering work like in the rebase editor.
   */
  runPlan(session: RepositorySession, plan: RebasePlan, o: RebaseRunOptions = {}) {
    const valid = plan.validate();
    const edited = valid.ok ? RebasePlan.of(plan.entries, { upstream: 'HEAD' }) : undefined;
    const checked: Result<RebasePlan> = valid.ok && edited !== undefined ? ok(edited) : valid;
    return this.commandWith(
      checked,
      session,
      'rebase',
      (p) => ({
        upstream: 'HEAD',
        root: false,
        plan: p.entries,
        rebaseMerges: false,
        ...(o.autostash === undefined ? {} : { autostash: o.autostash }),
        updateRefs: false,
      }),
      o,
    );
  }

  /** Continues the cherry-pick in progress. */
  continue(session: RepositorySession, o?: RunOptions) {
    return this.command(session, 'rewrite.continue', { expect: 'cherryPick' }, o);
  }

  /** Skips the commit the cherry-pick stopped at. */
  skip(session: RepositorySession, o?: RunOptions) {
    return this.command(session, 'rewrite.skip', { expect: 'cherryPick' }, o);
  }

  /** Aborts the cherry-pick in progress. */
  abort(session: RepositorySession, o?: RunOptions) {
    return this.command(session, 'rewrite.abort', { expect: 'cherryPick' }, o);
  }
}
