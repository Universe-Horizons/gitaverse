/**
 * The remote method group (Registry of methods over Facade services): `remote.*`, `fetch.*`,
 * `autoFetch.*`, `pull.*`, `push.*`, `clone.*`, `credential.*`, `proxy.*` and `lfs.*`, and the
 * events `network.progress`, `credential.requested`, `credential.resolved` and
 * `autoFetch.started/finished/failed`.
 *
 * Handlers only resolve the repository session, convert wire values to service requests and map
 * the results to DTOs; every mutation runs through the command pipeline (locking, snapshots,
 * journal and refresh are the pipeline's). The operation id of a request is its correlation id,
 * so a client can `commands.cancel` it (local group) before `op.started` arrives. Network
 * progress of `fetch.run` and `clone.run` is throttled into `network.progress` events; the
 * progress of `pull.run` and `push.run` is the pipeline's `op.progress`.
 */
import { type z } from 'zod';

import {
  defineMethod,
  dto,
  type EventSink,
  type MethodGroup,
  type MethodSpec,
  type RequestContext,
} from '@git-averse/api';
import {
  type AutoFetchScheduler,
  type CloneOptions,
  type CloneService,
  type CredentialRequestFlow,
  type CredentialResponse,
  type FetchService,
  type LfsService,
  type ProgressEvent,
  type ProxyService,
  type PullService,
  type PushService,
  type RemoteServices,
  type RemoteService,
  type RepositoryRegistry,
  type RepositorySession,
  type RunOptions,
} from '@git-averse/application';
import { parseRepoId } from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  secret,
  type Secret,
  type AsyncResult,
  type Release,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

import { remoteDto } from './dto.js';
import { ProgressThrottle } from './progress.js';
import { remoteSchemas, type RemoteEventName, type RemoteMethodName } from './schemas.js';

/** The part of {@link RemoteServices} the group uses (so tests can supply small fakes). */
export interface RemoteApiServices {
  readonly remotes: Pick<
    RemoteService,
    'list' | 'add' | 'remove' | 'rename' | 'setUrl' | 'lsRemote'
  >;
  readonly fetch: Pick<FetchService, 'fetch'>;
  readonly pull: Pick<PullService, 'pull'>;
  readonly push: Pick<PushService, 'push' | 'pushTags' | 'deleteRemoteRefs' | 'resolve'>;
  readonly clone: Pick<CloneService, 'clone'>;
  readonly credentials: Pick<
    CredentialRequestFlow,
    'respond' | 'pending' | 'remembered' | 'forgetSession' | 'forgetAll' | 'events'
  >;
  readonly proxy: Pick<ProxyService, 'current' | 'configure' | 'read' | 'write'>;
  readonly lfs: Pick<LfsService, 'status' | 'track' | 'untrack'>;
  readonly autoFetch: Pick<
    AutoFetchScheduler,
    'configure' | 'pause' | 'resume' | 'status' | 'pauses' | 'events'
  >;
  readonly commitAndPush: RemoteServices['commitAndPush'];
}

/** Collaborators of {@link remoteMethods}. */
export interface RemoteDeps {
  /** `createRemoteServices(...)` of the host. */
  readonly services: RemoteApiServices;
  /** Where repository ids resolve to sessions (the host's `RepositoryRegistry`). */
  readonly sessions: Pick<RepositoryRegistry, 'get'>;
  /** Times progress throttling. */
  readonly clock: Pick<ClockPort, 'monotonic' | 'setTimeout'>;
}

/** Names of the group's methods. */
export const remoteMethodNames = Object.keys(remoteSchemas.methods) as readonly RemoteMethodName[];

/** Names of the group's events. */
export const remoteEventNames = Object.keys(remoteSchemas.events) as readonly RemoteEventName[];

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

/** Whether `s` can only be a URL or an absolute path, never a remote name (`ls-remote` without a repository). */
function isUrlLike(s: string): boolean {
  return (
    s.includes('://') ||
    /^[A-Za-z]:[\\/]/.test(s) ||
    s.startsWith('/') ||
    s.startsWith('\\\\') ||
    /^[^/\\:]+@[^/\\:]+:/.test(s)
  );
}

/** Builds the method group over the remote services. */
export function remoteMethods(deps: RemoteDeps): MethodGroup {
  const { services } = deps;
  const m = remoteSchemas.methods;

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

  /** Creates the throttled progress forwarder of one network operation. */
  function progressOf(
    ctx: RequestContext,
    operation: string,
    repoId: string | undefined,
  ): { readonly push: (e: ProgressEvent) => void; readonly close: () => void } {
    const throttle = new ProgressThrottle({
      clock: deps.clock,
      intervalMs: ctx.limits.progressThrottleMs,
      emit: (e) => {
        ctx.emit(
          'network.progress',
          remoteDto.progressEvent({ opId: ctx.correlationId, operation, repoId }, e),
          repoId === undefined ? undefined : { repoId },
        );
      },
    });
    return {
      push: (e) => {
        throttle.push(e);
      },
      close: () => {
        throttle.close();
      },
    };
  }

  const pushRequest = (p: {
    readonly branch?: string | undefined;
    readonly force?: 'lease' | false | undefined;
    readonly expect?: string | null | undefined;
    readonly setUpstream?:
      boolean | { readonly remote: string; readonly branch: string } | undefined;
    readonly followTags?: boolean | undefined;
    readonly noVerify?: boolean | undefined;
  }) =>
    strip({
      branch: p.branch,
      force: p.force,
      expect: p.expect,
      setUpstream: p.setUpstream,
      followTags: p.followTags,
      noVerify: p.noVerify,
    });

  const methods: Record<RemoteMethodName, MethodSpec> = {
    // --- remotes ------------------------------------------------------------------------
    'remote.list': onRepo(m['remote.list'], async (s, _p, ctx) => {
      const r = await services.remotes.list(s, ctx.options);
      return r.ok ? ok({ remotes: r.value.map(remoteDto.remote) }) : r;
    }),
    'remote.add': onRepo(m['remote.add'], async (s, p, ctx) => {
      const r = await services.remotes.add(
        s,
        strip({ name: p.name, url: p.url, noTags: p.noTags }),
        runOptions(ctx),
      );
      return r.ok ? ok(remoteDto.commandResult(r.value, remoteDto.remote)) : r;
    }),
    'remote.remove': onRepo(m['remote.remove'], async (s, p, ctx) => {
      const r = await services.remotes.remove(s, p.name, runOptions(ctx));
      return r.ok ? ok(remoteDto.commandResult(r.value, remoteDto.remoteRemoveResult)) : r;
    }),
    'remote.rename': onRepo(m['remote.rename'], async (s, p, ctx) => {
      const r = await services.remotes.rename(s, p.from, p.to, runOptions(ctx));
      return r.ok ? ok(remoteDto.commandResult(r.value, remoteDto.remote)) : r;
    }),
    'remote.setUrl': onRepo(m['remote.setUrl'], async (s, p, ctx) => {
      const r = await services.remotes.setUrl(
        s,
        p.name,
        p.url,
        strip({ push: p.push }),
        runOptions(ctx),
      );
      return r.ok ? ok(remoteDto.commandResult(r.value, remoteDto.setUrlResult)) : r;
    }),
    'remote.refs': defineMethod(m['remote.refs'], async (ctx, p) => {
      let session: RepositorySession | null = null;
      if (p.repoId !== undefined) {
        const s = sessionOf(p.repoId);
        if (!s.ok) return s;
        session = s.value;
      } else if (!isUrlLike(p.remote)) {
        // Without a repository a bare name would be a path relative to the core's working
        // directory; only URLs and absolute paths are meaningful.
        return err(
          AppError.create({
            code: 'InvalidArgument',
            message: {
              key: 'error.api.remoteNeedsRepository',
              fallback: 'A remote name needs a repository; pass a URL or an absolute path.',
            },
          }),
        );
      }
      const r = await services.remotes.lsRemote(
        session,
        p.remote,
        strip({ ...ctx.options, heads: p.heads, tags: p.tags, patterns: p.patterns }),
      );
      return r.ok ? ok({ refs: r.value.refs.map(remoteDto.remoteRef), head: r.value.head }) : r;
    }),

    // --- fetch --------------------------------------------------------------------------
    'fetch.run': onRepo(m['fetch.run'], async (s, p, ctx) => {
      const progress = progressOf(ctx, 'fetch', s.id);
      try {
        const r = await services.fetch.fetch(
          s,
          strip({
            remotes: p.remotes,
            prune: p.prune,
            pruneTags: p.pruneTags,
            tags: p.tags,
            depth: p.depth,
            unshallow: p.unshallow,
          }),
          {
            ...runOptions(ctx),
            ...(p.record === undefined ? {} : { record: p.record }),
            onProgress: progress.push,
          },
        );
        if (!r.ok) return r;
        return ok({
          opId: ctx.correlationId,
          value: remoteDto.fetchValue(r.value),
          warnings: r.value.warnings.map(remoteDto.warning),
          ...(r.value.journalEntryId === undefined
            ? {}
            : { journalEntryId: r.value.journalEntryId }),
        });
      } finally {
        progress.close();
      }
    }),

    // --- auto-fetch ---------------------------------------------------------------------
    'autoFetch.configure': onRepo(m['autoFetch.configure'], (s, p) => {
      const r = services.autoFetch.configure(
        s,
        strip({ intervalMin: p.intervalMin, immediate: p.immediate }),
      );
      return Promise.resolve(r.ok ? ok(null) : r);
    }),
    'autoFetch.status': onRepo(m['autoFetch.status'], (s) => {
      const st = services.autoFetch.status(s);
      const pauses = [...services.autoFetch.pauses];
      return Promise.resolve(
        ok(
          st === undefined
            ? { configured: false, pauses }
            : {
                configured: true,
                intervalMin: st.intervalMin,
                running: st.running,
                due: st.due,
                failures: st.failures,
                nextAt: st.nextAt,
                pauses,
              },
        ),
      );
    }),
    'autoFetch.pause': defineMethod(m['autoFetch.pause'], (_ctx, p) => {
      services.autoFetch.pause(p.reason);
      return Promise.resolve(ok({ pauses: [...services.autoFetch.pauses] }));
    }),
    'autoFetch.resume': defineMethod(m['autoFetch.resume'], (_ctx, p) => {
      services.autoFetch.resume(p.reason);
      return Promise.resolve(ok({ pauses: [...services.autoFetch.pauses] }));
    }),

    // --- pull and push ------------------------------------------------------------------
    'pull.run': onRepo(m['pull.run'], async (s, p, ctx) => {
      const r = await services.pull.pull(
        s,
        strip({ mode: p.mode, autostash: p.autostash }),
        runOptions(ctx),
      );
      return r.ok ? ok(remoteDto.commandResult(r.value, remoteDto.pullValue)) : r;
    }),
    'push.run': onRepo(m['push.run'], async (s, p, ctx) => {
      const r = await services.push.push(s, pushRequest(p), runOptions(ctx));
      return r.ok ? ok(remoteDto.commandResult(r.value, remoteDto.pushValue)) : r;
    }),
    'push.preview': onRepo(m['push.preview'], async (s, p, ctx) => {
      const r = await services.push.resolve(s, pushRequest(p), ctx.options);
      return r.ok ? ok(remoteDto.pushPlan(r.value)) : r;
    }),
    'push.tags': onRepo(m['push.tags'], async (s, p, ctx) => {
      const r = await services.push.pushTags(
        s,
        strip({ remote: p.remote, tags: p.tags === 'all' ? ('all' as const) : [...p.tags] }),
        runOptions(ctx),
      );
      return r.ok ? ok(remoteDto.commandResult(r.value, remoteDto.pushRefsValue)) : r;
    }),
    'push.deleteRefs': onRepo(m['push.deleteRefs'], async (s, p, ctx) => {
      if ((p.branches?.length ?? 0) + (p.tags?.length ?? 0) === 0) {
        return err(
          AppError.create({
            code: 'InvalidArgument',
            message: { key: 'error.api.noRefs', fallback: 'Choose at least one branch or tag.' },
          }),
        );
      }
      const r = await services.push.deleteRemoteRefs(
        s,
        strip({ remote: p.remote, branches: p.branches, tags: p.tags }),
        runOptions(ctx),
      );
      return r.ok ? ok(remoteDto.commandResult(r.value, remoteDto.pushRefsValue)) : r;
    }),
    'push.commitAndPush': onRepo(m['push.commitAndPush'], async (s, p, ctx) => {
      const r = await services.commitAndPush(
        s,
        strip({
          message: p.commit.message,
          amend: p.commit.amend,
          noVerify: p.commit.noVerify,
          sign: p.commit.sign,
          coAuthors: p.commit.coAuthors,
          allowEmpty: p.commit.allowEmpty,
        }),
        p.push === undefined ? {} : pushRequest(p.push),
        runOptions(ctx),
      );
      return r.ok ? ok(remoteDto.commitAndPushValue(r.value)) : r;
    }),

    // --- clone --------------------------------------------------------------------------
    'clone.run': defineMethod(m['clone.run'], async (ctx, p) => {
      const progress = progressOf(ctx, 'clone', undefined);
      try {
        const opts: CloneOptions = strip({
          depth: p.depth,
          since: p.since,
          singleBranch: p.singleBranch,
          branch: p.branch,
          filter: p.filter,
          sparsePaths: p.sparsePaths,
          recurseSubmodules: p.recurseSubmodules,
          bare: p.bare,
          noCheckout: p.noCheckout,
          origin: p.origin,
          noTags: p.noTags,
          lfsSkipSmudge: p.lfsSkipSmudge,
        });
        const r = await services.clone.clone(p.url, p.dest, opts, {
          ...ctx.options,
          onProgress: progress.push,
        });
        return r.ok ? ok({ path: r.value.path, kinds: [...r.value.kinds] }) : r;
      } finally {
        progress.close();
      }
    }),

    // --- credentials --------------------------------------------------------------------
    'credential.respond': defineMethod(m['credential.respond'], (_ctx, p) => {
      const a = p.answer;
      let response: CredentialResponse | null;
      let password: string | undefined;
      if (a === null) response = null;
      else if ('accept' in a) response = { accept: a.accept };
      else {
        password = a.password;
        response = strip({
          username: a.username,
          // The wire carries the password as text; from here on it is a `Secret`. The brand is
          // a compile-time cast: the value is registered for redaction (below) only once the
          // flow accepted the answer, so rejected junk never masks text in later logs.
          password: a.password === undefined ? undefined : (a.password as Secret),
          remember: a.remember,
        });
      }
      const r = services.credentials.respond(p.requestId, response);
      if (!r.ok) return Promise.resolve(r);
      if (password !== undefined) secret(password);
      return Promise.resolve(ok(null));
    }),
    'credential.pending': defineMethod(m['credential.pending'], () =>
      Promise.resolve(
        ok({ requests: services.credentials.pending().map(remoteDto.credentialRequest) }),
      ),
    ),
    'credential.remembered': defineMethod(m['credential.remembered'], () =>
      Promise.resolve(ok({ keys: [...services.credentials.remembered()] })),
    ),
    'credential.forgetSession': defineMethod(m['credential.forgetSession'], (_ctx, p) => {
      services.credentials.forgetSession(p.host);
      return Promise.resolve(ok(null));
    }),
    'credential.forgetAll': defineMethod(m['credential.forgetAll'], async (ctx) => {
      const r = await services.credentials.forgetAll(ctx.options);
      return r.ok ? ok(null) : r;
    }),

    // --- proxy --------------------------------------------------------------------------
    'proxy.get': defineMethod(m['proxy.get'], () =>
      Promise.resolve(ok({ settings: remoteDto.proxySettings(services.proxy.current()) })),
    ),
    'proxy.set': defineMethod(m['proxy.set'], (_ctx, p) => {
      const r = services.proxy.configure(p.settings === null ? null : strip(p.settings));
      return Promise.resolve(r.ok ? ok(null) : r);
    }),
    'proxy.readConfig': onRepo(m['proxy.readConfig'], async (s, _p, ctx) => {
      const r = await services.proxy.read(s, ctx.options);
      return r.ok ? ok(remoteDto.gitProxyConfig(r.value)) : r;
    }),
    'proxy.writeConfig': onRepo(m['proxy.writeConfig'], async (s, p, ctx) => {
      const r = await services.proxy.write(
        s,
        strip({ proxy: p.proxy, caInfo: p.caInfo }),
        p.scope,
        ctx.options,
      );
      return r.ok ? ok(null) : r;
    }),

    // --- LFS ----------------------------------------------------------------------------
    'lfs.status': onRepo(m['lfs.status'], async (s, _p, ctx) => {
      const r = await services.lfs.status(s, ctx.options);
      return r.ok ? ok(remoteDto.lfsStatus(r.value)) : r;
    }),
    'lfs.track': onRepo(m['lfs.track'], async (s, p, ctx) => {
      const r = await services.lfs.track(s, p.patterns, ctx.options);
      return r.ok ? ok({ added: [...r.value.added] }) : r;
    }),
    'lfs.untrack': onRepo(m['lfs.untrack'], async (s, p, ctx) => {
      const r = await services.lfs.untrack(s, p.patterns, ctx.options);
      return r.ok ? ok({ removed: [...r.value.removed] }) : r;
    }),
  };

  const start = (sink: EventSink): Release => bridgeEvents(services, sink);

  return { name: 'remote', methods, events: remoteSchemas.events, start };
}

/**
 * Forwards the credential flow's and the auto-fetch scheduler's events to `sink`, scoped to the
 * repository they concern (credential prompts of a clone or a URL listing have no repository and
 * go to every connection). Texts are redacted like every DTO.
 */
export function bridgeEvents(
  services: Pick<RemoteApiServices, 'credentials' | 'autoFetch'>,
  sink: EventSink,
): Release {
  const releases: Release[] = [
    services.credentials.events.on('credential.requested', (e) => {
      sink.emit(
        'credential.requested',
        remoteDto.credentialRequest(e),
        e.repoId === undefined ? undefined : { repoId: e.repoId },
      );
    }),
    services.credentials.events.on('credential.resolved', (e) => {
      // The outcome carries no repository; a resolution is useful to every connection that saw
      // the request, and reveals nothing but an opaque id.
      sink.emit('credential.resolved', { requestId: e.requestId, outcome: e.outcome });
    }),
    services.autoFetch.events.on('autoFetch.started', (e) => {
      sink.emit('autoFetch.started', { repoId: e.repoId }, { repoId: e.repoId });
    }),
    services.autoFetch.events.on('autoFetch.finished', (e) => {
      sink.emit(
        'autoFetch.finished',
        { repoId: e.repoId, updates: e.updates },
        { repoId: e.repoId },
      );
    }),
    services.autoFetch.events.on('autoFetch.failed', (e) => {
      sink.emit(
        'autoFetch.failed',
        { repoId: e.repoId, error: dto.error(e.error), retryInMs: e.retryInMs },
        { repoId: e.repoId },
      );
    }),
  ];
  return {
    release: () => {
      for (const r of releases) r.release();
    },
  };
}
