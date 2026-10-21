/**
 * The local method group (Registry of methods over Facade services): `commands.*`, `undo.*`,
 * `staging.*`, `commit.*`, `branch.*`, `tag.*`, `stash.*`, `history.*`, `worktree.*`,
 * `submodule.*`, `ignore.*`, `init.*`, `hooks.*`, `signing.*`, and the events `op.started`,
 * `op.output`, `op.progress`, `op.finished` and `journal.changed`.
 *
 * Handlers only resolve the repository session, convert wire strings to domain values and call
 * the services; every mutation runs through the command pipeline, so locking, snapshots, the
 * journal and refresh are the pipeline's. The operation id of a request is its correlation id,
 * so a client can `commands.cancel` it before `op.started` arrives.
 */
import { type z } from 'zod';

import {
  defineMethod,
  dto,
  type EventSink,
  type MethodGroup,
  type MethodSpec,
} from '@git-averse/api';
import {
  initTemplates,
  type CommandExecutor,
  type CommandRegistry,
  type CommandResult,
  type LocalServices,
  type RepositoryRegistry,
  type RepositorySession,
  type RunOptions,
  type SigningService,
  type UndoJournal,
} from '@git-averse/application';
import {
  parseOid,
  parseRepoId,
  parseRepoRelativePath,
  type HunkSelection,
  type Oid,
} from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  secret,
  type AsyncResult,
  type Release,
  type Result,
} from '@git-averse/kernel';

import { localDto, redactedText } from './dto.js';
import { commandKindMethods } from './method-names.js';
import {
  commandResultSchema,
  localSchemas,
  type LocalEventName,
  type LocalMethodName,
} from './schemas.js';

/** Collaborators of {@link localMethods}. */
export interface LocalDeps {
  readonly executor: CommandExecutor;
  readonly registry: CommandRegistry;
  readonly journal: UndoJournal;
  readonly services: LocalServices;
  readonly signing: SigningService;
  /**
   * Where repository ids resolve to sessions (the host's `RepositoryRegistry`). Additive: the
   * plan's dependency list has no way to find the session of a `repoId`.
   */
  readonly sessions: Pick<RepositoryRegistry, 'get'>;
}

/** Names of the group's methods. */
export const localMethodNames = Object.keys(localSchemas.methods) as readonly LocalMethodName[];

/** Names of the group's events. */
export const localEventNames = Object.keys(localSchemas.events) as readonly LocalEventName[];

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

function parseAll<T>(items: readonly string[], parse: (s: string) => Result<T>): Result<T[]> {
  const out: T[] = [];
  for (const item of items) {
    const r = parse(item);
    if (!r.ok) return r;
    out.push(r.value);
  }
  return ok(out);
}

function toSelection(p: {
  readonly path: string;
  readonly hunks: readonly {
    readonly index: number;
    readonly lines?: readonly number[] | undefined;
  }[];
}): Result<HunkSelection> {
  const path = parseRepoRelativePath(p.path);
  if (!path.ok) return path;
  return ok({
    path: path.value,
    hunks: p.hunks.map((h) =>
      h.lines === undefined ? { index: h.index } : { index: h.index, lines: [...h.lines] },
    ),
  });
}

/** Builds the method group over the local services. */
export function localMethods(deps: LocalDeps): MethodGroup {
  const { executor, registry, journal, services, signing } = deps;
  const m = localSchemas.methods;

  const sessionOf = (repoId: string): Result<RepositorySession> => {
    const id = parseRepoId(repoId);
    if (!id.ok) return id;
    const s = deps.sessions.get(id.value);
    return s === undefined ? repoNotOpen(repoId) : ok(s);
  };

  /** Options of a command: the request's signal and priority, and its correlation id as opId. */
  const runOptions = (ctx: {
    readonly options: object;
    readonly correlationId: string;
  }): RunOptions => ({ ...ctx.options, opId: ctx.correlationId });

  /** A method that resolves the session, then runs a command through a service. */
  function mutation<S extends z.ZodType<{ readonly repoId: string }>>(
    params: S,
    run: (
      session: RepositorySession,
      p: z.infer<S>,
      o: RunOptions,
    ) => AsyncResult<CommandResult> | Promise<Result<never>>,
  ): MethodSpec {
    return defineMethod({ params, result: commandResultSchema }, async (ctx, p: z.infer<S>) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const r = await run(s.value, p, runOptions(ctx));
      return r.ok ? ok(localDto.commandResult(r.value)) : r;
    });
  }

  /** A read method that resolves the session. */
  function query<P extends z.ZodType<{ readonly repoId: string }>, R extends z.ZodTypeAny>(
    schema: { readonly params: P; readonly result: R },
    run: (session: RepositorySession, p: z.infer<P>, o: RunOptions) => AsyncResult<z.input<R>>,
  ): MethodSpec {
    return defineMethod(schema, async (ctx, p: z.infer<P>) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      return run(s.value, p, runOptions(ctx));
    });
  }

  const asOid = (s: string): Result<Oid> => parseOid(s);

  const methods: Record<LocalMethodName, MethodSpec> = {
    // --- commands -----------------------------------------------------------------------
    'commands.run': mutation(m['commands.run'].params, (session, p, o) =>
      executor.run(session, { type: p.spec.type, params: p.spec.params }, o),
    ),
    'commands.list': defineMethod(m['commands.list'], () =>
      Promise.resolve(
        ok({
          commands: registry.list().map((d) => ({
            type: d.type,
            kind: d.kind,
            undoable: d.undoable,
            cancellable: d.cancellable,
          })),
        }),
      ),
    ),
    'commands.cancel': defineMethod(m['commands.cancel'], (_ctx, p) => {
      executor.cancel(p.opId);
      return Promise.resolve(ok(null));
    }),

    // --- undo ---------------------------------------------------------------------------
    'undo.entries': query(m['undo.entries'], async (session, _p, o) => {
      const r = await journal.load(session, o);
      return r.ok ? ok({ entries: r.value.map(localDto.journalEntry) }) : r;
    }),
    'undo.undo': mutation(m['undo.undo'].params, async (session, _p, o) => {
      const r = await journal.undo(session, executor, o);
      return r.ok ? ok({ ...r.value, value: localDto.journalEntry(r.value.value) }) : r;
    }),
    'undo.redo': mutation(m['undo.redo'].params, async (session, _p, o) => {
      const r = await journal.redo(session, executor, o);
      return r.ok ? ok({ ...r.value, value: localDto.journalEntry(r.value.value) }) : r;
    }),
    'undo.prune': query(m['undo.prune'], async (session, p, o) => {
      const r = await journal.prune(session, strip({ count: p.count, days: p.days }), o);
      return r.ok ? ok(null) : r;
    }),

    // --- staging ------------------------------------------------------------------------
    'staging.stage': mutation(m['staging.stage'].params, (s, p, o) =>
      services.staging.stage(s, p.paths, o),
    ),
    'staging.unstage': mutation(m['staging.unstage'].params, (s, p, o) =>
      services.staging.unstage(s, p.paths, o),
    ),
    'staging.stageHunks': mutation(m['staging.stageHunks'].params, (s, p, o) => {
      const sel = toSelection(p.selection);
      if (!sel.ok) return Promise.resolve(sel);
      return services.staging.stageHunks(s, sel.value, { ...o, ...strip({ context: p.context }) });
    }),
    'staging.unstageHunks': mutation(m['staging.unstageHunks'].params, (s, p, o) => {
      const sel = toSelection(p.selection);
      if (!sel.ok) return Promise.resolve(sel);
      return services.staging.unstageHunks(s, sel.value, {
        ...o,
        ...strip({ context: p.context }),
      });
    }),
    'staging.applyPatch': mutation(m['staging.applyPatch'].params, (s, p, o) =>
      services.staging.applyPatch(
        s,
        p.patch,
        strip({ index: p.index, worktree: p.worktree, reverse: p.reverse }),
        o,
      ),
    ),
    'staging.discard': mutation(m['staging.discard'].params, (s, p, o) => {
      const flags = strip({ staged: p.staged, untracked: p.untracked, ignored: p.ignored });
      if (p.target.kind === 'paths') return services.staging.discard(s, p.target.paths, flags, o);
      const sel = toSelection(p.target.selection);
      if (!sel.ok) return Promise.resolve(sel);
      return services.staging.discard(s, sel.value, flags, {
        ...o,
        ...strip({ context: p.target.context }),
      });
    }),
    'staging.clean': mutation(m['staging.clean'].params, (s, p, o) =>
      services.staging.clean(
        s,
        strip({ paths: p.paths, directories: p.directories, ignored: p.ignored }),
        o,
      ),
    ),
    'staging.revertHunk': mutation(m['staging.revertHunk'].params, (s, p, o) => {
      const oid = asOid(p.oid);
      if (!oid.ok) return Promise.resolve(oid);
      const sel = toSelection(p.selection);
      if (!sel.ok) return Promise.resolve(sel);
      return services.staging.revertHunkFromCommit(
        s,
        oid.value,
        sel.value,
        strip({ toIndex: p.toIndex }),
        { ...o, ...strip({ context: p.context }) },
      );
    }),
    'staging.restore': mutation(m['staging.restore'].params, (s, p, o) => {
      const oid = asOid(p.oid);
      if (!oid.ok) return Promise.resolve(oid);
      return services.staging.restoreFromCommit(s, oid.value, p.paths, o);
    }),

    // --- commit -------------------------------------------------------------------------
    'commit.create': mutation(m['commit.create'].params, (s, p, o) =>
      services.commit.commit(
        s,
        strip({
          message: p.message,
          amend: p.amend,
          noVerify: p.noVerify,
          sign: p.sign,
          coAuthors: p.coAuthors,
          allowEmpty: p.allowEmpty,
        }),
        o,
      ),
    ),
    'commit.amendMessage': mutation(m['commit.amendMessage'].params, (s, p, o) =>
      services.commit.amendMessage(s, p.message, o),
    ),
    'commit.template': query(m['commit.template'], async (s, _p, o) => {
      const r = await services.commit.template(s, o);
      return r.ok ? ok({ text: r.value.text, source: r.value.source }) : r;
    }),
    'commit.previewTrailers': defineMethod(m['commit.previewTrailers'], (_ctx, p) =>
      Promise.resolve(ok({ message: services.commit.previewTrailers(p.message, p.coAuthors) })),
    ),

    // --- branch -------------------------------------------------------------------------
    'branch.create': mutation(m['branch.create'].params, (s, p, o) =>
      services.branch.create(
        s,
        p.name,
        strip({ startPoint: p.startPoint, force: p.force, track: p.track }),
        o,
      ),
    ),
    'branch.delete': mutation(m['branch.delete'].params, (s, p, o) =>
      services.branch.delete(s, p.names, strip({ remote: p.remote, force: p.force }), o),
    ),
    'branch.rename': mutation(m['branch.rename'].params, (s, p, o) =>
      services.branch.rename(s, p.from, p.to, strip({ force: p.force }), o),
    ),
    'branch.checkout': mutation(m['branch.checkout'].params, (s, p, o) =>
      services.branch.checkout(
        s,
        p.target,
        strip({ policy: p.policy ?? 'refuse', createBranch: p.createBranch, detach: p.detach }),
        o,
      ),
    ),
    'branch.setUpstream': mutation(m['branch.setUpstream'].params, (s, p, o) =>
      services.branch.setUpstream(s, p.branch, p.upstream, o),
    ),

    // --- tag ----------------------------------------------------------------------------
    'tag.create': mutation(m['tag.create'].params, (s, p, o) =>
      services.tag.create(
        s,
        p.name,
        strip({ target: p.target, message: p.message, sign: p.sign, force: p.force }),
        o,
      ),
    ),
    'tag.delete': mutation(m['tag.delete'].params, (s, p, o) => services.tag.delete(s, p.names, o)),
    'tag.rename': mutation(m['tag.rename'].params, (s, p, o) =>
      services.tag.rename(s, p.from, p.to, o),
    ),
    'tag.move': mutation(m['tag.move'].params, (s, p, o) =>
      services.tag.move(s, p.name, p.target, o),
    ),

    // --- stash --------------------------------------------------------------------------
    'stash.list': query(m['stash.list'], async (s, _p, o) => {
      const r = await services.stash.list(s, o);
      return r.ok ? ok({ stashes: r.value.map(localDto.stash) }) : r;
    }),
    'stash.push': mutation(m['stash.push'].params, (s, p, o) =>
      services.stash.push(
        s,
        strip({
          message: p.message,
          paths: p.paths,
          includeUntracked: p.includeUntracked,
          keepIndex: p.keepIndex,
          staged: p.staged,
        }),
        o,
      ),
    ),
    'stash.apply': mutation(m['stash.apply'].params, (s, p, o) =>
      services.stash.apply(s, p.index, strip({ reinstateIndex: p.reinstateIndex }), o),
    ),
    'stash.pop': mutation(m['stash.pop'].params, (s, p, o) =>
      services.stash.pop(s, p.index, strip({ reinstateIndex: p.reinstateIndex }), o),
    ),
    'stash.drop': mutation(m['stash.drop'].params, (s, p, o) =>
      services.stash.drop(s, p.indices, o),
    ),
    'stash.applyPaths': mutation(m['stash.applyPaths'].params, (s, p, o) =>
      services.stash.applyPaths(s, p.index, p.paths, strip({ staged: p.staged }), o),
    ),
    'stash.rename': mutation(m['stash.rename'].params, (s, p, o) =>
      services.stash.rename(s, p.index, p.message, o),
    ),

    // --- history ------------------------------------------------------------------------
    'history.reset': mutation(m['history.reset'].params, (s, p, o) =>
      services.history.reset(s, p.target, p.mode ?? 'mixed', o),
    ),
    'history.revert': mutation(m['history.revert'].params, (s, p, o) => {
      const oids = parseAll(p.oids, asOid);
      if (!oids.ok) return Promise.resolve(oids);
      return services.history.revert(
        s,
        oids.value,
        strip({ noCommit: p.noCommit, mainline: p.mainline }),
        o,
      );
    }),

    // --- worktree -----------------------------------------------------------------------
    'worktree.list': query(m['worktree.list'], async (s, _p, o) => {
      const r = await services.worktree.list(s, o);
      return r.ok ? ok({ worktrees: r.value.map(localDto.worktree) }) : r;
    }),
    'worktree.add': mutation(m['worktree.add'].params, (s, p, o) =>
      services.worktree.add(
        s,
        strip({
          path: p.path,
          branch: p.branch,
          newBranch: p.newBranch,
          commitish: p.commitish,
          detach: p.detach,
          force: p.force,
        }),
        o,
      ),
    ),
    'worktree.remove': mutation(m['worktree.remove'].params, (s, p, o) =>
      services.worktree.remove(
        s,
        p.path,
        strip({ force: p.force ?? false, deleteBranch: p.deleteBranch }),
        o,
      ),
    ),
    'worktree.lock': mutation(m['worktree.lock'].params, (s, p, o) =>
      services.worktree.lock(s, p.path, p.reason, o),
    ),
    'worktree.unlock': mutation(m['worktree.unlock'].params, (s, p, o) =>
      services.worktree.unlock(s, p.path, o),
    ),
    'worktree.prune': mutation(m['worktree.prune'].params, (s, _p, o) =>
      services.worktree.prune(s, o),
    ),

    // --- submodule ----------------------------------------------------------------------
    'submodule.list': query(m['submodule.list'], async (s, _p, o) => {
      const r = await services.submodule.list(s, o);
      return r.ok ? ok({ submodules: r.value.map(localDto.submodule) }) : r;
    }),
    'submodule.add': mutation(m['submodule.add'].params, (s, p, o) =>
      services.submodule.add(
        s,
        strip({ url: p.url, path: p.path, name: p.name, branch: p.branch }),
        o,
      ),
    ),
    'submodule.init': mutation(m['submodule.init'].params, (s, p, o) =>
      services.submodule.init(s, p.paths, o),
    ),
    'submodule.update': mutation(m['submodule.update'].params, (s, p, o) =>
      services.submodule.update(
        s,
        strip({ paths: p.paths, init: p.init, recursive: p.recursive }),
        o,
      ),
    ),
    'submodule.remove': mutation(m['submodule.remove'].params, (s, p, o) =>
      services.submodule.remove(s, p.path, o),
    ),

    // --- ignore -------------------------------------------------------------------------
    'ignore.add': mutation(m['ignore.add'].params, (s, p, o) =>
      services.ignore.ignore(s, { pattern: p.pattern, file: p.file ?? 'root' }, o),
    ),
    'ignore.stopTracking': mutation(m['ignore.stopTracking'].params, (s, p, o) =>
      services.ignore.stopTracking(s, p.paths, o),
    ),

    // --- init ---------------------------------------------------------------------------
    'init.create': defineMethod(m['init.create'], async (ctx, p) => {
      const { path, ...rest } = p;
      const { licence, ...others } = rest;
      const r = await services.init.init(
        path,
        {
          ...strip(others),
          ...(licence === undefined
            ? {}
            : { licence: typeof licence === 'string' ? licence : strip(licence) }),
        },
        ctx.options,
      );
      if (!r.ok) return r;
      return ok({
        info: dto.repository(r.value.info),
        created: [...r.value.created],
        skipped: [...r.value.skipped],
      });
    }),
    'init.templates': defineMethod(m['init.templates'], () =>
      Promise.resolve(
        ok({
          gitignore: [...initTemplates.gitignore.keys()].sort(),
          licences: [...initTemplates.licences.keys()].sort(),
        }),
      ),
    ),

    // --- hooks --------------------------------------------------------------------------
    'hooks.list': query(m['hooks.list'], async (s, _p, o) => {
      const r = await services.hooks.list(s, o);
      return r.ok ? ok(localDto.hooksView(r.value)) : r;
    }),
    'hooks.setPath': mutation(m['hooks.setPath'].params, (s, p, o) =>
      services.hooks.setHooksPath(s, p.path, o),
    ),
    'hooks.setEnabled': mutation(m['hooks.setEnabled'].params, (s, p, o) =>
      services.hooks.setEnabled(s, p.name, p.enabled, o),
    ),

    // --- signing ------------------------------------------------------------------------
    'signing.status': query(m['signing.status'], async (s, _p, o) => {
      const r = await signing.status(s, o);
      return r.ok ? ok(localDto.signingStatus(r.value)) : r;
    }),
    'signing.listGpgKeys': defineMethod(m['signing.listGpgKeys'], async (ctx) => {
      const r = await signing.listGpgKeys(ctx.options);
      return r.ok ? ok({ keys: r.value.map(localDto.gpgKey) }) : r;
    }),
    'signing.generateGpgKey': defineMethod(m['signing.generateGpgKey'], async (ctx, p) => {
      const { passphrase, ...rest } = p;
      const r = await signing.generateGpgKey(
        { ...strip(rest), ...(passphrase === undefined ? {} : { passphrase: secret(passphrase) }) },
        ctx.options,
      );
      return r.ok ? ok(localDto.gpgKey(r.value)) : r;
    }),
    'signing.listSshKeys': defineMethod(m['signing.listSshKeys'], async (ctx) => {
      const r = await signing.listSshKeys(ctx.options);
      return r.ok ? ok({ keys: r.value.map(localDto.sshKey) }) : r;
    }),
    'signing.configure': mutation(m['signing.configure'].params, (s, p, o) =>
      signing.configure(
        s,
        strip({
          format: p.format,
          key: p.key,
          program: p.program,
          signCommits: p.signCommits,
          signTags: p.signTags,
          scope: p.scope,
          allowedSignersFile: p.allowedSignersFile,
        }),
        o,
      ),
    ),
    'signing.signers.list': query(m['signing.signers.list'], async (s, _p, o) => {
      const r = await signing.allowedSigners.read(s, o);
      return r.ok ? ok({ signers: r.value.map(localDto.allowedSigner) }) : r;
    }),
    'signing.signers.add': query(m['signing.signers.add'], async (s, p, o) => {
      const r = await signing.allowedSigners.add(s, { name: p.name, email: p.email }, p.key, o);
      return r.ok ? ok(null) : r;
    }),
    'signing.signers.remove': query(m['signing.signers.remove'], async (s, p, o) => {
      const r = await signing.allowedSigners.remove(s, { name: p.name, email: p.email }, o);
      return r.ok ? ok(null) : r;
    }),
    'signing.verify': query(m['signing.verify'], async (s, p, o) => {
      const oid = asOid(p.oid);
      if (!oid.ok) return oid;
      const r = await signing.verify(s, oid.value, o);
      return r.ok ? ok(localDto.signature(r.value)) : r;
    }),
  };

  const start = (sink: EventSink): Release => bridgeEvents(executor, sink);

  return { name: 'local', methods, events: localSchemas.events, start };
}

/**
 * Forwards the executor's `op.*` and `journal.changed` events to `sink`, scoped to the
 * repository of the operation (output and progress carry only the operation id, so the scope is
 * remembered from `op.started`). Output text is redacted like every DTO: hooks and git echo
 * whatever they are given, including URLs with credentials.
 */
export function bridgeEvents(executor: Pick<CommandExecutor, 'events'>, sink: EventSink): Release {
  const repoOf = new Map<string, string>();
  const releases: Release[] = [
    executor.events.on('op.started', (e) => {
      repoOf.set(e.opId, e.repoId);
      sink.emit(
        'op.started',
        {
          opId: e.opId,
          repoId: e.repoId,
          type: e.type,
          description: localDto.message(e.description),
        },
        { repoId: e.repoId },
      );
    }),
    executor.events.on('op.output', (e) => {
      const repoId = repoOf.get(e.opId);
      if (repoId === undefined) return;
      sink.emit(
        'op.output',
        { opId: e.opId, stream: e.stream, text: redactedText(e.text) },
        { repoId },
      );
    }),
    executor.events.on('op.progress', (e) => {
      const repoId = repoOf.get(e.opId);
      if (repoId === undefined) return;
      const p = e.progress;
      sink.emit(
        'op.progress',
        {
          opId: e.opId,
          progress: {
            phase: p.phase,
            ...(p.done === undefined ? {} : { done: p.done }),
            ...(p.total === undefined ? {} : { total: p.total }),
            ...(p.message === undefined ? {} : { message: localDto.message(p.message) }),
          },
        },
        { repoId },
      );
    }),
    executor.events.on('op.finished', (e) => {
      const repoId = repoOf.get(e.opId);
      repoOf.delete(e.opId);
      if (repoId === undefined) return;
      sink.emit(
        'op.finished',
        {
          opId: e.opId,
          result: e.result,
          ...(e.error === undefined ? {} : { error: dto.error(e.error) }),
          warnings: e.warnings.map(localDto.warning),
        },
        { repoId },
      );
    }),
    executor.events.on('journal.changed', (e) => {
      sink.emit('journal.changed', { repoId: e.repoId }, { repoId: e.repoId });
    }),
  ];
  return {
    release: () => {
      for (const r of releases) r.release();
      repoOf.clear();
    },
  };
}

/** Which method runs each command kind (the table the "every handler has a method" test reads). */
export { commandKindMethods };
