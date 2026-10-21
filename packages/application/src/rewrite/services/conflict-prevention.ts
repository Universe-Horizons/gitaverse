/**
 * `ConflictPreventionService` (F-098): checks HEAD against target branches with
 * `git merge-tree --write-tree` (nothing but objects is written) and reports which targets
 * would conflict, so the host can offer a rebase or merge early. `attach` re-checks after every
 * ref change (a fetch), debounced.
 */
import { parseRevspec, type Oid, type Ref } from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Release,
  type TimerSource,
} from '@git-averse/kernel';

import type { RepositorySession } from '../../session/index.js';
import { isAbort, rewriteFail, shortRef } from '../internal/support.js';
import type { RewritePorts } from '../ports.js';

import { RewriteFacade, type RewriteServiceDeps } from './facade.js';

/** The verdict for one target. */
export type PreventionStatus =
  /** The target is contained in HEAD: nothing to merge. */
  | 'upToDate'
  /** HEAD is contained in the target: a fast-forward, no conflicts possible. */
  | 'fastForward'
  /** The merge would be clean. */
  | 'clean'
  /** The merge would conflict on `conflicts`. */
  | 'conflicts'
  /** No common history. */
  | 'unrelated'
  /** The check failed (`error` holds the code). */
  | 'error';

/** One checked target. */
export interface PreventionTarget {
  /** Full ref name of the target. */
  readonly ref: string;
  /** Short display name. */
  readonly name: string;
  readonly oid: Oid;
  readonly status: PreventionStatus;
  /** Conflicted paths (status `conflicts`). */
  readonly conflicts: readonly string[];
  readonly error?: string;
}

/** The result of a check. */
export interface PreventionReport {
  /** The checked commit (HEAD). */
  readonly source: Oid;
  readonly targets: readonly PreventionTarget[];
  /** True when any target would conflict. */
  readonly conflicted: boolean;
}

/** Options of {@link ConflictPreventionService.check}. */
export interface PreventionOptions extends CallOptions {
  /**
   * Target patterns over local and remote branch names (`main`, `origin/main`, `origin/*`,
   * `refs/heads/release/*`); `*` matches within one path segment, `**` across segments; a
   * leading `!` excludes. Default: the upstream of the checked-out branch.
   */
  readonly targets?: readonly string[];
  /** Most targets checked (default 20). */
  readonly maxTargets?: number;
}

/** Converts a target pattern into a regular expression over full and short names. */
function patternRegExp(pattern: string): RegExp {
  let out = '';
  for (let i = 0; i < pattern.length; i++) {
    const c = pattern.charAt(i);
    if (c === '*') {
      if (pattern.charAt(i + 1) === '*') {
        out += '.*';
        i++;
      } else {
        out += '[^/]*';
      }
    } else if (c === '?') {
      out += '[^/]';
    } else {
      out += c.replace(/[.+^${}()|[\]\\]/g, '\\$&');
    }
  }
  return new RegExp(`^${out}$`);
}

/**
 * The refs matching `patterns` (in pattern order, each ref once): a ref matches a pattern by its
 * full name or its short name (`main`, `origin/main`); `!` patterns remove earlier matches.
 */
export function matchTargets(
  patterns: readonly string[],
  refs: readonly Pick<Ref, 'name'>[],
): string[] {
  // A Set keeps insertion order with O(1) membership: linear in refs × patterns.
  const chosen = new Set<string>();
  for (const raw of patterns) {
    const exclude = raw.startsWith('!');
    const re = patternRegExp(exclude ? raw.slice(1) : raw);
    for (const r of refs) {
      const n = r.name;
      if (n.endsWith('/HEAD') || !(re.test(n) || re.test(shortRef(n)))) continue;
      if (exclude) chosen.delete(n);
      else chosen.add(n);
    }
  }
  return [...chosen];
}

/** Options of {@link ConflictPreventionService.attach}. */
export interface PreventionWatchOptions {
  readonly targets?: readonly string[];
  /** Quiet time after the last ref change before checking (default 1500 ms). */
  readonly debounceMs?: number;
  readonly onReport: (report: PreventionReport) => void;
  /** Called when a check fails (other than by cancellation). */
  readonly onError?: (error: AppError) => void;
}

/** Dependencies of {@link ConflictPreventionService}. */
export interface ConflictPreventionDeps extends RewriteServiceDeps {
  /** Debounce timers of `attach`. */
  readonly clock?: TimerSource;
}

/** Early conflict detection against target branches. */
export class ConflictPreventionService extends RewriteFacade {
  readonly #clock: TimerSource | undefined;

  constructor(deps: ConflictPreventionDeps) {
    super(deps);
    this.#clock = deps.clock;
  }

  /**
   * Checks HEAD against every target (sequentially, cancellable between and during checks).
   * A target that fails is reported with status `error`; cancellation is returned.
   *
   * @returns Err with `Unsupported` without rewrite ports, `PreconditionFailed` for an unborn
   * HEAD.
   */
  async check(
    session: RepositorySession,
    o: PreventionOptions = {},
  ): AsyncResult<PreventionReport> {
    const ports = this.ports(session);
    if (!ports.ok) return ports;
    const repo = session.info;
    const engine = session.engine;
    const head = await engine.discovery.head(repo, o);
    if (!head.ok) return head;
    const source = head.value.oid;
    if (source === undefined) {
      return rewriteFail('PreconditionFailed', 'unbornHead', 'The repository has no commits yet.');
    }
    const refs = await engine.refs.list(repo, { patterns: ['refs/heads/', 'refs/remotes/'] }, o);
    if (!refs.ok) return refs;
    let names: string[];
    if (o.targets === undefined) {
      const current = refs.value.find((r) => r.name === head.value.ref);
      names = current?.upstream === undefined ? [] : [current.upstream];
    } else {
      names = matchTargets(o.targets, refs.value);
    }
    names = names.filter((n) => n !== head.value.ref).slice(0, Math.max(0, o.maxTargets ?? 20));
    const byName = new Map<string, Ref>(refs.value.map((r) => [r.name, r]));
    const out: PreventionTarget[] = [];
    for (const name of names) {
      if (o.signal?.aborted === true) return err(AppError.cancelled());
      const ref = byName.get(name);
      if (ref === undefined) continue;
      const t = await this.#checkOne(session, ports.value, source, ref, o);
      if (!t.ok) return t;
      out.push(t.value);
    }
    return ok({ source, targets: out, conflicted: out.some((t) => t.status === 'conflicts') });
  }

  async #checkOne(
    session: RepositorySession,
    ports: RewritePorts,
    source: Oid,
    ref: Ref,
    o: CallOptions,
  ): AsyncResult<PreventionTarget> {
    const repo = session.info;
    const log = session.engine.log;
    const base = { ref: ref.name, name: shortRef(ref.name), oid: ref.oid, conflicts: [] };
    const failed = (e: AppError): AsyncResult<PreventionTarget> =>
      Promise.resolve(isAbort(e) ? err(e) : ok({ ...base, status: 'error', error: e.code }));
    const ours = parseRevspec(source);
    const theirs = parseRevspec(ref.oid);
    if (!ours.ok) return failed(ours.error);
    if (!theirs.ok) return failed(theirs.error);
    const contained = await log.isAncestor(repo, theirs.value, ours.value, o);
    if (!contained.ok) return failed(contained.error);
    if (contained.value) return ok({ ...base, status: 'upToDate' });
    const ff = await log.isAncestor(repo, ours.value, theirs.value, o);
    if (!ff.ok) return failed(ff.error);
    if (ff.value) return ok({ ...base, status: 'fastForward' });
    const preview = await ports.merge.preview(repo, null, ours.value, theirs.value, o);
    if (!preview.ok) {
      if (preview.error.code === 'UnrelatedHistories') return ok({ ...base, status: 'unrelated' });
      return failed(preview.error);
    }
    return ok({
      ...base,
      status: preview.value.clean ? 'clean' : 'conflicts',
      conflicts: preview.value.conflicts.map((c) => c.path),
    });
  }

  /**
   * Checks now and again after every ref change (debounced; a running check is cancelled when a
   * new one starts). Needs the `clock` dependency for the debounce. The handle stops watching.
   */
  attach(session: RepositorySession, w: PreventionWatchOptions): Release {
    const clock = this.#clock;
    const debounce = Math.max(0, w.debounceMs ?? 1500);
    let timer: Release | undefined;
    let running: AbortController | undefined;
    let stopped = false;
    const run = async (): Promise<void> => {
      running?.abort();
      const controller = new AbortController();
      running = controller;
      try {
        const r = await this.check(session, {
          ...(w.targets === undefined ? {} : { targets: w.targets }),
          signal: controller.signal,
          priority: 'background',
        });
        if (stopped || controller.signal.aborted) return;
        if (r.ok) w.onReport(r.value);
        else if (!isAbort(r.error)) w.onError?.(r.error);
      } catch (e: unknown) {
        session.logger.error('conflict prevention listener threw', { error: e });
      } finally {
        if (running === controller) running = undefined;
      }
    };
    const schedule = (): void => {
      if (stopped) return;
      timer?.release();
      if (clock === undefined || debounce === 0) {
        void run();
        return;
      }
      timer = clock.setTimeout(() => {
        timer = undefined;
        void run();
      }, debounce);
    };
    const off = session.events.on('repo.changed', (e) => {
      if (e.areas.includes('refs') || e.areas.includes('head')) schedule();
    });
    void run();
    return {
      release: () => {
        if (stopped) return;
        stopped = true;
        timer?.release();
        running?.abort();
        off.release();
      },
    };
  }
}
