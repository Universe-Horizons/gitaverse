/**
 * The rewrite method group (Registry of methods over Facade services): `merge.*`, `rebase.*`,
 * `cherryPick.*`, `operation.*` (the in-progress banner and Continue / Skip / Abort) and
 * `conflicts.*`, and the event `operation.changed`.
 *
 * Handlers only resolve the repository session, convert wire values to service requests and
 * map the results to DTOs; every mutation runs through the command pipeline (locking,
 * snapshots, journal and refresh are the pipeline's). The operation id of a request is its
 * correlation id, so a client can `commands.cancel` it (local group) before `op.started`
 * arrives.
 */
import { type z } from 'zod';

import {
  defineMethod,
  type EventSink,
  type MethodGroup,
  type MethodSpec,
  type RequestContext,
} from '@git-averse/api';
import {
  RebasePlan,
  type CherryPickService,
  type ConflictService,
  type MergeService,
  type OperationStateService,
  type RebaseService,
  type RepositoryRegistry,
  type RepositorySession,
  type RunOptions,
  type SquashMergeService,
} from '@git-averse/application';
import { parseRepoId } from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type Logger,
  type Release,
  type Result,
} from '@git-averse/kernel';

import { rewriteDto } from './dto.js';
import { rewriteSchemas, type RewriteEventName, type RewriteMethodName } from './schemas.js';

/** The part of the rewrite services the group uses (so tests can supply small fakes). */
export interface RewriteApiServices {
  readonly merge: Pick<MergeService, 'merge' | 'fastForward' | 'analyze'>;
  readonly squashMerge: Pick<SquashMergeService, 'squash' | 'suggestedMessage'>;
  readonly rebase: Pick<RebaseService, 'plan' | 'run' | 'rebase' | 'reword' | 'drop'>;
  readonly cherryPick: Pick<CherryPickService, 'pick' | 'plan' | 'runPlan'>;
  readonly conflicts: Pick<
    ConflictService,
    'list' | 'stages' | 'parse' | 'takeSide' | 'resolve' | 'markResolved' | 'launchTool'
  >;
  readonly operationState: Pick<
    OperationStateService,
    'get' | 'watch' | 'continue' | 'skip' | 'abort'
  >;
}

/** Collaborators of {@link rewriteMethods}. */
export interface RewriteDeps {
  /** `createRewriteServices(...)` of the host. */
  readonly services: RewriteApiServices;
  /** Where repository ids resolve to sessions (the host's `RepositoryRegistry`). */
  readonly sessions: Pick<RepositoryRegistry, 'get' | 'list' | 'events'>;
  /** Logs banner bridge failures (default: dropped). */
  readonly logger?: Pick<Logger, 'error'>;
}

/** Names of the group's methods. */
export const rewriteMethodNames = Object.keys(
  rewriteSchemas.methods,
) as readonly RewriteMethodName[];

/** Names of the group's events. */
export const rewriteEventNames = Object.keys(rewriteSchemas.events) as readonly RewriteEventName[];

type Defined<T> = { [K in keyof T]: Exclude<T[K], undefined> };

/** Drops `undefined` members, which `exactOptionalPropertyTypes` services do not accept. */
function strip<T extends object>(o: T): Defined<T> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(o)) if (v !== undefined) out[k] = v;
  // Every remaining member is defined by construction, which is what `Defined<T>` says.
  return out as Defined<T>;
}

function repoNotOpen(repoId: string): Result<never> {
  return err(
    AppError.create({
      code: 'NotFound',
      message: {
        key: 'error.api.repoNotOpen',
        fallback: 'Repository {repoId} is not open.',
        params: { repoId },
      },
    }),
  );
}

function invalid(key: string, fallback: string): Result<never> {
  return err(AppError.create({ code: 'InvalidArgument', message: { key, fallback } }));
}

/** Builds the method group over the rewrite services. */
export function rewriteMethods(deps: RewriteDeps): MethodGroup {
  const { services } = deps;
  const m = rewriteSchemas.methods;

  const sessionOf = (repoId: string): Result<RepositorySession> => {
    const id = parseRepoId(repoId);
    if (!id.ok) return id;
    const s = deps.sessions.get(id.value);
    return s === undefined ? repoNotOpen(repoId) : ok(s);
  };

  const runOptions = (ctx: RequestContext): RunOptions => ({
    ...ctx.options,
    opId: ctx.correlationId,
  });

  /** A method on one repository: resolves the session first. */
  function onRepo<P extends z.ZodType<{ readonly repoId: string }>, R extends z.ZodTypeAny>(
    schema: { readonly params: P; readonly result: R },
    run: (
      session: RepositorySession,
      p: z.infer<P>,
      ctx: RequestContext,
    ) => AsyncResult<z.input<R>>,
  ): MethodSpec {
    return defineMethod(schema, async (ctx, p: z.infer<P>) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      return run(s.value, p, ctx);
    });
  }

  const rangeOf = (r: z.infer<(typeof rewriteSchemas.methods)['rebase.plan']['params']>['range']) =>
    strip(r);

  const rebaseOptions = (
    p: {
      readonly rebaseMerges?: boolean | 'rebase-cousins' | undefined;
      readonly autostash?: boolean | undefined;
      readonly updateRefs?: boolean | undefined;
    },
    ctx: RequestContext,
  ) =>
    strip({
      ...runOptions(ctx),
      rebaseMerges: p.rebaseMerges,
      autostash: p.autostash,
      updateRefs: p.updateRefs,
    });

  const methods: Record<RewriteMethodName, MethodSpec> = {
    // --- merge --------------------------------------------------------------------------
    'merge.run': onRepo(m['merge.run'], async (s, p, ctx) => {
      const r = await services.merge.merge(
        s,
        p.source,
        strip({
          ...runOptions(ctx),
          ff: p.ff,
          message: p.message,
          allowUnrelatedHistories: p.allowUnrelatedHistories,
          noVerify: p.noVerify,
        }),
      );
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.outcome)) : r;
    }),
    'merge.fastForward': onRepo(m['merge.fastForward'], async (s, p, ctx) => {
      const r = await services.merge.fastForward(
        s,
        p.target,
        strip({ ...runOptions(ctx), branch: p.branch }),
      );
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.outcome)) : r;
    }),
    'merge.squash': onRepo(m['merge.squash'], async (s, p, ctx) => {
      const r = await services.squashMerge.squash(
        s,
        p.source,
        strip({ ...runOptions(ctx), allowUnrelatedHistories: p.allowUnrelatedHistories }),
      );
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.outcome)) : r;
    }),
    'merge.squashMessage': onRepo(m['merge.squashMessage'], async (s, p, ctx) => {
      const r = await services.squashMerge.suggestedMessage(s, p.source, ctx.options);
      return r.ok ? ok({ message: r.value }) : r;
    }),
    'merge.analyze': onRepo(m['merge.analyze'], async (s, p, ctx) => {
      const r = await services.merge.analyze(s, p.source, strip({ ...ctx.options, ours: p.ours }));
      return r.ok ? ok(rewriteDto.mergeAnalysis(r.value)) : r;
    }),

    // --- rebase -------------------------------------------------------------------------
    'rebase.plan': onRepo(m['rebase.plan'], async (s, p, ctx) => {
      const r = await services.rebase.plan(
        s,
        rangeOf(p.range),
        strip({ ...ctx.options, limit: p.limit }),
      );
      return r.ok ? ok(rewriteDto.plan(r.value)) : r;
    }),
    'rebase.todo': defineMethod(m['rebase.todo'], (_ctx, p) => {
      const plan = RebasePlan.of(p.entries, p.range === undefined ? undefined : strip(p.range));
      const valid = plan.validate();
      return Promise.resolve(valid.ok ? ok(rewriteDto.plan(valid.value)) : valid);
    }),
    'rebase.parseTodo': defineMethod(m['rebase.parseTodo'], (_ctx, p) => {
      const plan = RebasePlan.fromTodo(
        p.text,
        p.range === undefined ? {} : { range: strip(p.range) },
      );
      return Promise.resolve(plan.ok ? ok(rewriteDto.plan(plan.value)) : plan);
    }),
    'rebase.run': onRepo(m['rebase.run'], async (s, p, ctx) => {
      const range = p.range === undefined ? undefined : rangeOf(p.range);
      const options = rebaseOptions(p, ctx);
      if (p.plan !== undefined) {
        const plan = RebasePlan.of(p.plan, range);
        const r = await services.rebase.run(s, plan, options);
        return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.outcome)) : r;
      }
      if (range === undefined) {
        return invalid('error.api.rebaseNoRange', 'A rebase needs a range or a plan.');
      }
      const r = await services.rebase.rebase(s, range, options);
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.outcome)) : r;
    }),
    'rebase.reword': onRepo(m['rebase.reword'], async (s, p, ctx) => {
      const r = await services.rebase.reword(
        s,
        p.oid,
        p.message,
        strip({ ...runOptions(ctx), autostash: p.autostash }),
      );
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.outcome)) : r;
    }),
    'rebase.drop': onRepo(m['rebase.drop'], async (s, p, ctx) => {
      const r = await services.rebase.drop(
        s,
        p.oids,
        strip({ ...runOptions(ctx), autostash: p.autostash }),
      );
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.outcome)) : r;
    }),

    // --- cherry-pick --------------------------------------------------------------------
    'cherryPick.run': onRepo(m['cherryPick.run'], async (s, p, ctx) => {
      const r = await services.cherryPick.pick(
        s,
        p.oids,
        strip({
          ...runOptions(ctx),
          mainline: p.mainline,
          noCommit: p.noCommit,
          recordOrigin: p.recordOrigin,
          allowEmpty: p.allowEmpty,
          keepRedundant: p.keepRedundant,
        }),
      );
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.cherryPickResult)) : r;
    }),
    'cherryPick.plan': onRepo(m['cherryPick.plan'], async (s, p, ctx) => {
      const r = await services.cherryPick.plan(s, p.oids, ctx.options);
      return r.ok ? ok(rewriteDto.plan(r.value)) : r;
    }),
    'cherryPick.runPlan': onRepo(m['cherryPick.runPlan'], async (s, p, ctx) => {
      const r = await services.cherryPick.runPlan(
        s,
        RebasePlan.of(p.plan),
        strip({ ...runOptions(ctx), autostash: p.autostash }),
      );
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.outcome)) : r;
    }),

    // --- the banner and the sequencer ---------------------------------------------------
    'operation.state': onRepo(m['operation.state'], async (s, _p, ctx) => {
      const r = await services.operationState.get(s, ctx.options);
      return r.ok ? ok(rewriteDto.banner(r.value)) : r;
    }),
    'operation.continue': onRepo(m['operation.continue'], async (s, p, ctx) => {
      const r = await services.operationState.continue(
        s,
        strip({ ...runOptions(ctx), expect: p.expect }),
      );
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.sequenceResult)) : r;
    }),
    'operation.skip': onRepo(m['operation.skip'], async (s, p, ctx) => {
      const r = await services.operationState.skip(
        s,
        strip({ ...runOptions(ctx), expect: p.expect }),
      );
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.sequenceResult)) : r;
    }),
    'operation.abort': onRepo(m['operation.abort'], async (s, p, ctx) => {
      const r = await services.operationState.abort(
        s,
        strip({ ...runOptions(ctx), expect: p.expect }),
      );
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.abortResult)) : r;
    }),

    // --- conflicts ----------------------------------------------------------------------
    'conflicts.list': onRepo(m['conflicts.list'], async (s, _p, ctx) => {
      const r = await services.conflicts.list(s, ctx.options);
      return r.ok ? ok(rewriteDto.conflictList(r.value)) : r;
    }),
    'conflicts.stages': onRepo(m['conflicts.stages'], async (s, p, ctx) => {
      const r = await services.conflicts.stages(
        s,
        p.path,
        strip({ ...ctx.options, maxBytes: p.maxBytes }),
      );
      return r.ok ? ok(rewriteDto.conflictStages(r.value)) : r;
    }),
    'conflicts.parse': onRepo(m['conflicts.parse'], async (s, p, ctx) => {
      const r = await services.conflicts.parse(s, p.path, ctx.options);
      return r.ok ? ok(rewriteDto.conflictFileView(r.value)) : r;
    }),
    'conflicts.takeSide': onRepo(m['conflicts.takeSide'], async (s, p, ctx) => {
      const r = await services.conflicts.takeSide(s, p.paths, p.side, runOptions(ctx));
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.resolvedResult)) : r;
    }),
    'conflicts.resolve': onRepo(m['conflicts.resolve'], async (s, p, ctx) => {
      const r = await services.conflicts.resolve(s, p.path, p.resolution, runOptions(ctx));
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.resolvedResult)) : r;
    }),
    'conflicts.markResolved': onRepo(m['conflicts.markResolved'], async (s, p, ctx) => {
      const r = await services.conflicts.markResolved(s, p.paths, runOptions(ctx));
      return r.ok ? ok(rewriteDto.commandResult(r.value, rewriteDto.resolvedResult)) : r;
    }),
    'conflicts.launchTool': onRepo(m['conflicts.launchTool'], async (s, p, ctx) => {
      const r = await services.conflicts.launchTool(
        s,
        p.path,
        strip({
          executable: p.tool.executable,
          args: p.tool.args,
          trustExitCode: p.tool.trustExitCode,
        }),
        ctx.options,
      );
      return r.ok ? ok({ exitCode: r.value.exitCode, resolved: r.value.resolved }) : r;
    }),
  };

  const start = (sink: EventSink): Release => bridgeBanner(deps, sink);

  return { name: 'rewrite', methods, events: rewriteSchemas.events, start };
}

/**
 * Watches the banner of every open repository (those open now and those opened later; the
 * watch of a closed one stops) and emits `operation.changed` to the connections watching it.
 * The first banner of a repository is only sent when an operation is in progress (a client
 * asks `operation.state` when it opens a repository); every later change is sent, the return
 * to `none` included.
 */
export function bridgeBanner(
  deps: Pick<RewriteDeps, 'services' | 'sessions'> & Partial<Pick<RewriteDeps, 'logger'>>,
  sink: EventSink,
): Release {
  const watches = new Map<string, Release>();
  const watch = (id: string): void => {
    if (watches.has(id)) return;
    const parsed = parseRepoId(id);
    if (!parsed.ok) return;
    const session = deps.sessions.get(parsed.value);
    if (session === undefined) return;
    let first = true;
    const handle = deps.services.operationState.watch(session, (banner) => {
      const initial = first;
      first = false;
      if (initial && banner.kind === 'none') return;
      try {
        sink.emit(
          'operation.changed',
          { repoId: id, banner: rewriteDto.banner(banner) },
          { repoId: id },
        );
      } catch (e: unknown) {
        deps.logger?.error('operation.changed emit failed', { error: e });
      }
    });
    watches.set(id, handle);
  };
  const unwatch = (id: string): void => {
    watches.get(id)?.release();
    watches.delete(id);
  };
  for (const summary of deps.sessions.list()) watch(summary.id);
  const opened = deps.sessions.events.on('repo.opened', (e) => {
    watch(e.summary.id);
  });
  const closed = deps.sessions.events.on('repo.closed', (e) => {
    unwatch(e.id);
  });
  return {
    release: () => {
      opened.release();
      closed.release();
      for (const id of [...watches.keys()]) unwatch(id);
    },
  };
}
