/** `MergeService` (F-085, F-086, F-098 preview) and `SquashMergeService` (F-099). */
import { parseRevspec, type Oid } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import type { RunOptions } from '../../commands/index.js';
import type { RepositorySession } from '../../session/index.js';
import { rangeCommits } from '../internal/history.js';
import { rev, rewriteFail, shortRef } from '../internal/support.js';
import type { MergePreview } from '../ports.js';
import type { FastForwardMode } from '../types.js';

import { RewriteFacade } from './facade.js';

/** Options of {@link MergeService.merge}. */
export interface MergeRequest extends RunOptions {
  /** Default `auto`. */
  readonly ff?: FastForwardMode;
  readonly message?: string;
  readonly allowUnrelatedHistories?: boolean;
  /** Skip the `pre-merge-commit` and `commit-msg` hooks. */
  readonly noVerify?: boolean;
}

/** What merging `theirs` into `ours` would do. */
export interface MergeAnalysis {
  readonly ours: Oid;
  readonly theirs: Oid;
  /** `null` for unrelated histories. */
  readonly mergeBase: Oid | null;
  /** `theirs` is already contained in `ours`. */
  readonly upToDate: boolean;
  /** `ours` is an ancestor of `theirs` (F-086 "Fast-forward X to Y"). */
  readonly fastForward: boolean;
  /** The merge computed by `merge-tree` (absent when up to date or for unrelated histories). */
  readonly preview?: MergePreview;
}

/** Options of {@link MergeService.analyze}. */
export interface MergeAnalyzeOptions extends CallOptions {
  /** The receiving side (default HEAD). */
  readonly ours?: string;
}

/** Merging branches into the checked-out branch. */
export class MergeService extends RewriteFacade {
  /** Merges `source` (a branch, ref or commit) into HEAD (F-085). */
  merge(session: RepositorySession, source: string, o: MergeRequest = {}) {
    return this.command(
      session,
      'merge',
      {
        source,
        ff: o.ff ?? 'auto',
        ...(o.message === undefined ? {} : { message: o.message }),
        allowUnrelatedHistories: o.allowUnrelatedHistories ?? false,
        noVerify: o.noVerify ?? false,
      },
      o,
    );
  }

  /**
   * Fast-forwards a local branch (default: the checked-out one) to `target` (F-086); refused
   * with `NonFastForward` when it is not an ancestor.
   */
  fastForward(
    session: RepositorySession,
    target: string,
    o: RunOptions & { readonly branch?: string } = {},
  ) {
    return this.command(
      session,
      'merge.fastForward',
      { target, ...(o.branch === undefined ? {} : { branch: o.branch }) },
      o,
    );
  }

  /**
   * What merging `source` would do, without touching index or worktree: up to date,
   * fast-forward, or the `merge-tree` result with its conflicts (F-098, merge preview).
   *
   * @returns Err with `UnknownRevision`, `Unsupported` without rewrite ports.
   */
  async analyze(
    session: RepositorySession,
    source: string,
    o: MergeAnalyzeOptions = {},
  ): AsyncResult<MergeAnalysis> {
    const ports = this.ports(session);
    if (!ports.ok) return ports;
    const repo = session.info;
    const log = session.engine.log;
    const oursRev = parseRevspec(o.ours ?? 'HEAD');
    if (!oursRev.ok) return oursRev;
    const theirsRev = parseRevspec(source);
    if (!theirsRev.ok) return theirsRev;
    const ours = await log.revParse(repo, oursRev.value, o);
    if (!ours.ok) return ours;
    const theirs = await log.revParse(repo, theirsRev.value, o);
    if (!theirs.ok) return theirs;
    const oursAt = rev(ours.value);
    const theirsAt = rev(theirs.value);
    const base = await log.mergeBase(repo, oursAt, theirsAt, o);
    if (!base.ok) return base;
    const upToDate = base.value === theirs.value;
    const fastForward = !upToDate && base.value === ours.value;
    const result = {
      ours: ours.value,
      theirs: theirs.value,
      mergeBase: base.value,
      upToDate,
      fastForward,
    };
    if (upToDate || base.value === null) return ok(result);
    const preview = await ports.value.merge.preview(repo, null, oursAt, theirsAt, o);
    if (!preview.ok) return preview;
    return ok({ ...result, preview: preview.value });
  }

  /** Aborts the merge in progress. */
  abort(session: RepositorySession, o?: RunOptions) {
    return this.command(session, 'rewrite.abort', { expect: 'merge' }, o);
  }

  /** Concludes the merge in progress (all conflicts resolved): `git merge --continue`. */
  continue(session: RepositorySession, o?: RunOptions) {
    return this.command(session, 'rewrite.continue', { expect: 'merge' }, o);
  }
}

/** Most commit subjects listed in a suggested squash message. */
const squashMessageMaxCommits = 1000;

/** Squash merges: the changes of a branch staged as one commit to write (F-099). */
export class SquashMergeService extends RewriteFacade {
  /** Stages the changes of `source` without committing. */
  squash(
    session: RepositorySession,
    source: string,
    o: RunOptions & { readonly allowUnrelatedHistories?: boolean } = {},
  ) {
    return this.command(
      session,
      'merge.squash',
      { source, allowUnrelatedHistories: o.allowUnrelatedHistories ?? false },
      o,
    );
  }

  /**
   * A suggested message for the squash commit: a title naming the source and the subjects of
   * the squashed commits, oldest first (at most 1000; a final line says how many more).
   */
  async suggestedMessage(
    session: RepositorySession,
    source: string,
    o?: CallOptions,
  ): AsyncResult<string> {
    const range = parseRevspec(`HEAD..${source}`);
    if (!range.ok || source.startsWith('-')) {
      return rewriteFail('InvalidArgument', 'squash.source', 'Not a revision.', { source });
    }
    const commits = await rangeCommits(
      session.engine.log,
      session.info,
      range.value,
      squashMessageMaxCommits,
      o,
    );
    if (!commits.ok) return commits;
    const lines = commits.value.commits.map((c) => `* ${c.subject}`);
    if (commits.value.truncated) lines.push('* ...');
    const title = `Squashed merge of ${shortRef(source)}`;
    return ok(lines.length === 0 ? `${title}\n` : `${title}\n\n${lines.join('\n')}\n`);
  }
}
