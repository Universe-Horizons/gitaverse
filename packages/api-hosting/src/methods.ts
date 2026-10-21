/**
 * The hosting method group (Registry of methods over Facade services): providers, accounts,
 * OAuth sign-in, repositories, forks and SSH keys of an account, and for an open repository its
 * hosted remotes, pull requests (list, create, merge, review, diff, checkout), CI status,
 * decorations, the issue tracker setting and issues (including branch-from-issue). Events:
 * `oauth.started/completed/failed`, `account.connected/updated/disconnected` and
 * `circuit.opened/halfOpened/closed`.
 *
 * Handlers only resolve the repository session or the account, convert wire values to service
 * requests and map the results to DTOs. Everything that changes the repository (PR checkout,
 * branch from issue) runs through the services, i.e. the command pipeline (locking, snapshots,
 * journal and refresh are the pipeline's); the operation id of such a request is its
 * correlation id, so `commands.cancel` can name it. Calls to the hosting service are not
 * journaled: they change the server, not the repository.
 *
 * Tokens: the wire carries a token only in `hosting.account.connect`; the handler brands it
 * `Secret` (which registers it for redaction) before it reaches the service. No result or event
 * has a field that could hold one.
 */
import { type z } from 'zod';

import {
  defineMethod,
  type EventSink,
  type MethodGroup,
  type MethodSpec,
  type RequestContext,
} from '@git-averse/api';
import type {
  AccountService,
  BranchFromIssue,
  DefaultTrackerService,
  HostedRepoId,
  HostingAccount,
  HostingProviderPort,
  IntegrationServices,
  IssueService,
  OAuthService,
  PullRequestService,
  RemoteMatcher,
  RepositoryRegistry,
  RepositorySession,
  RunOptions,
} from '@git-averse/application';
import { parseRepoId } from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  secret,
  type AsyncResult,
  type Release,
  type Result,
} from '@git-averse/kernel';

import { hostingDto } from './dto.js';
import { hostingSchemas, type HostingEventName, type HostingMethodName } from './schemas.js';

/** The part of {@link IntegrationServices} the group uses (so tests can supply small fakes). */
export interface HostingApiServices {
  readonly registry: Pick<IntegrationServices['registry'], 'factories' | 'forAccount' | 'events'>;
  readonly accounts: Pick<
    AccountService,
    'list' | 'get' | 'connect' | 'update' | 'setDefault' | 'disconnect' | 'events'
  >;
  readonly oauth: Pick<OAuthService, 'start' | 'cancel' | 'active' | 'events'>;
  readonly matcher: Pick<RemoteMatcher, 'match' | 'primary'>;
  readonly pullRequests: Pick<
    PullRequestService,
    'list' | 'get' | 'forBranch' | 'templates' | 'create' | 'merge' | 'review' | 'diff' | 'checkout'
  >;
  readonly issues: Pick<IssueService, 'tracker' | 'list' | 'get' | 'create' | 'update'>;
  readonly branchFromIssue: Pick<BranchFromIssue, 'name' | 'create'>;
  readonly trackers: Pick<DefaultTrackerService, 'get' | 'set' | 'clear'>;
  readonly decorationsFor: IntegrationServices['decorationsFor'];
  readonly refreshDecorations: IntegrationServices['refreshDecorations'];
}

/** Collaborators of {@link hostingMethods}. */
export interface HostingDeps {
  /** `createIntegrationServices(...)` of the host. */
  readonly services: HostingApiServices;
  /** Where repository ids resolve to sessions (the host's `RepositoryRegistry`). */
  readonly sessions: Pick<RepositoryRegistry, 'get'>;
}

/** Names of the group's methods. */
export const hostingMethodNames = Object.keys(
  hostingSchemas.methods,
) as readonly HostingMethodName[];

/** Names of the group's events. */
export const hostingEventNames = Object.keys(hostingSchemas.events) as readonly HostingEventName[];

type Defined<T> = { [K in keyof T]: Exclude<T[K], undefined> };

/** Drops `undefined` members, which `exactOptionalPropertyTypes` services do not accept. */
function strip<T extends object>(o: T): Defined<T> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(o)) if (v !== undefined) out[k] = v;
  // Every remaining member is defined by construction, which is what `Defined<T>` says.
  return out as Defined<T>;
}

function notFound(key: string, fallback: string, params: Record<string, string>): Result<never> {
  return err(
    AppError.create({
      code: 'NotFound',
      message: { key: `error.hosting.${key}`, fallback, params },
    }),
  );
}

/** `NotFound` for a repository id that is not open (the key the other groups use). */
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

/** Builds the method group over the integration services. */
export function hostingMethods(deps: HostingDeps): MethodGroup {
  const { services } = deps;
  const m = hostingSchemas.methods;

  const sessionOf = (repoId: string): Result<RepositorySession> => {
    const id = parseRepoId(repoId);
    if (!id.ok) return id;
    const s = deps.sessions.get(id.value);
    // Same error (code and message key) as the read, local and remote groups.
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

  /** The account and its connection. */
  async function connectionOf(
    accountId: string,
    ctx: RequestContext,
  ): AsyncResult<{ readonly account: HostingAccount; readonly provider: HostingProviderPort }> {
    const account = await services.accounts.get(accountId, ctx.options);
    if (!account.ok) return account;
    const provider = services.registry.forAccount(account.value);
    if (provider === undefined) {
      return notFound('providerUnavailable', 'Hosting provider {id} is not available.', {
        id: account.value.providerId,
      });
    }
    return ok({ account: account.value, provider });
  }

  /** A method on the hosting service of an account. */
  function onAccount<P extends z.ZodType<{ readonly accountId: string }>, R extends z.ZodTypeAny>(
    schema: { readonly params: P; readonly result: R },
    run: (
      c: { readonly account: HostingAccount; readonly provider: HostingProviderPort },
      p: z.infer<P>,
      ctx: RequestContext,
    ) => AsyncResult<z.input<R>>,
  ): MethodSpec {
    return defineMethod(schema, async (ctx, p: z.infer<P>) => {
      const c = await connectionOf(p.accountId, ctx);
      if (!c.ok) return c;
      return run(c.value, p, ctx);
    });
  }

  /** The hosted repository `owner/name` on the account's host. */
  const repoOfAccount = (
    account: HostingAccount,
    p: { readonly owner: string; readonly name: string },
  ): HostedRepoId => ({ host: account.host, owner: p.owner, name: p.name });

  /** The issue tracker of a session with its provider and the account's login. */
  async function trackerOf(
    session: RepositorySession,
    ctx: RequestContext,
  ): AsyncResult<{
    readonly providerId: string;
    readonly repo: HostedRepoId;
    readonly login: string | undefined;
  }> {
    const t = await services.issues.tracker(session, ctx.options);
    if (!t.ok) return t;
    if (t.value === null) {
      return err(
        AppError.create({
          code: 'PreconditionFailed',
          message: {
            key: 'error.hosting.noTracker',
            fallback: 'This repository has no issue tracker.',
          },
          details: { reason: 'noTracker' },
        }),
      );
    }
    return ok({
      providerId: t.value.providerId,
      repo: t.value.repo,
      login: t.value.account?.login,
    });
  }

  const methods: Record<HostingMethodName, MethodSpec> = {
    // --- providers and accounts -------------------------------------------------------
    'hosting.provider.list': defineMethod(m['hosting.provider.list'], () =>
      Promise.resolve(
        ok({
          providers: services.registry.factories().map((f) =>
            hostingDto.provider({
              id: f.id,
              displayName: f.displayName,
              defaultHosts: f.defaultHosts,
              oauth: f.defaultHosts[0] !== undefined && f.oauth?.(f.defaultHosts[0]) !== undefined,
            }),
          ),
        }),
      ),
    ),
    'hosting.account.list': defineMethod(m['hosting.account.list'], async (ctx) => {
      const r = await services.accounts.list(ctx.options);
      return r.ok ? ok({ accounts: r.value.map(hostingDto.account) }) : r;
    }),
    'hosting.account.connect': defineMethod(m['hosting.account.connect'], async (ctx, p) => {
      // The wire carries the token as text; from here on it is a `Secret`. `secret()` registers
      // it for redaction before any provider call, so no error or log can echo it.
      const r = await services.accounts.connect(
        strip({
          providerId: p.providerId,
          host: p.host,
          baseUrl: p.baseUrl,
          token: secret(p.token),
          auth: 'pat' as const,
          scopes: p.scopes,
          owners: p.owners,
          makeDefault: p.makeDefault,
        }),
        ctx.options,
      );
      return r.ok ? ok({ account: hostingDto.account(r.value) }) : r;
    }),
    'hosting.account.update': defineMethod(m['hosting.account.update'], async (ctx, p) => {
      const r = await services.accounts.update(
        p.accountId,
        strip({ owners: p.owners, displayName: p.displayName }),
        ctx.options,
      );
      return r.ok ? ok({ account: hostingDto.account(r.value) }) : r;
    }),
    'hosting.account.setDefault': defineMethod(m['hosting.account.setDefault'], async (ctx, p) => {
      const r = await services.accounts.setDefault(p.accountId, ctx.options);
      return r.ok ? ok({ account: hostingDto.account(r.value) }) : r;
    }),
    'hosting.account.disconnect': defineMethod(m['hosting.account.disconnect'], async (ctx, p) => {
      const r = await services.accounts.disconnect(p.accountId, ctx.options);
      return r.ok ? ok(null) : r;
    }),
    'hosting.account.user': onAccount(m['hosting.account.user'], async (c, _p, ctx) => {
      const r = await c.provider.currentUser(ctx.options);
      return r.ok ? ok({ user: hostingDto.user(r.value) }) : r;
    }),

    // --- OAuth ---------------------------------------------------------------------------
    'hosting.oauth.start': defineMethod(m['hosting.oauth.start'], async (ctx, p) => {
      const r = await services.oauth.start(
        strip({
          providerId: p.providerId,
          host: p.host,
          baseUrl: p.baseUrl,
          flow: p.flow,
          owners: p.owners,
          makeDefault: p.makeDefault,
        }),
        ctx.options,
      );
      // The flow outlives this request; its outcome is the `oauth.completed` / `oauth.failed`
      // event, correlated by `flowId`.
      return r.ok ? ok({ flow: hostingDto.flowInfo(r.value.info) }) : r;
    }),
    'hosting.oauth.cancel': defineMethod(m['hosting.oauth.cancel'], (_ctx, p) =>
      Promise.resolve(ok({ cancelled: services.oauth.cancel(p.flowId) })),
    ),
    'hosting.oauth.active': defineMethod(m['hosting.oauth.active'], () =>
      Promise.resolve(ok({ flows: services.oauth.active().map(hostingDto.flowInfo) })),
    ),

    // --- repositories of an account ------------------------------------------------------
    'hosting.repo.list': onAccount(m['hosting.repo.list'], async (c, p, ctx) => {
      const r = await c.provider.repos(
        strip({
          affiliation: p.affiliation,
          owner: p.owner,
          search: p.search,
          cursor: p.cursor,
          perPage: p.perPage,
        }),
        ctx.options,
      );
      return r.ok
        ? ok({ items: r.value.items.map(hostingDto.repo), nextCursor: r.value.nextCursor })
        : r;
    }),
    'hosting.repo.get': onAccount(m['hosting.repo.get'], async (c, p, ctx) => {
      const r = await c.provider.repo(repoOfAccount(c.account, p), ctx.options);
      return r.ok ? ok({ repo: hostingDto.repo(r.value) }) : r;
    }),
    'hosting.repo.create': onAccount(m['hosting.repo.create'], async (c, p, ctx) => {
      const r = await c.provider.createRepo(
        strip({
          name: p.name,
          owner: p.owner,
          description: p.description,
          private: p.private,
          initialize: p.initialize,
        }),
        ctx.options,
      );
      return r.ok ? ok({ repo: hostingDto.repo(r.value) }) : r;
    }),
    'hosting.fork.list': onAccount(m['hosting.fork.list'], async (c, p, ctx) => {
      const r = await c.provider.forks.list(
        repoOfAccount(c.account, p),
        strip({ cursor: p.cursor, perPage: p.perPage }),
        ctx.options,
      );
      return r.ok
        ? ok({ items: r.value.items.map(hostingDto.repo), nextCursor: r.value.nextCursor })
        : r;
    }),
    'hosting.fork.create': onAccount(m['hosting.fork.create'], async (c, p, ctx) => {
      const r = await c.provider.forks.create(
        repoOfAccount(c.account, p),
        strip({ owner: p.forkOwner, name: p.forkName }),
        ctx.options,
      );
      return r.ok ? ok({ repo: hostingDto.repo(r.value) }) : r;
    }),
    'hosting.sshKey.upload': onAccount(m['hosting.sshKey.upload'], async (c, p, ctx) => {
      const r = await c.provider.uploadSshKey(p.title, p.publicKey, ctx.options);
      return r.ok ? ok({ id: r.value.id, title: r.value.title }) : r;
    }),

    // --- hosted remotes ------------------------------------------------------------------
    'hosting.remote.list': onRepo(m['hosting.remote.list'], async (s, _p, ctx) => {
      const r = await services.matcher.match(s, ctx.options);
      return r.ok ? ok({ remotes: r.value.map(hostingDto.hostedRemote) }) : r;
    }),

    // --- pull requests -------------------------------------------------------------------
    'hosting.pull.list': onRepo(m['hosting.pull.list'], async (s, p, ctx) => {
      const r = await services.pullRequests.list(
        s,
        strip({
          remote: p.remote,
          state: p.state,
          filter: p.filter,
          author: p.author,
          assignee: p.assignee,
          reviewer: p.reviewer,
          head: p.head,
          base: p.base,
          search: p.search,
          cursor: p.cursor,
          perPage: p.perPage,
        }),
        ctx.options,
      );
      return r.ok
        ? ok({
            items: r.value.items.map(hostingDto.pullRequest),
            nextCursor: r.value.nextCursor,
          })
        : r;
    }),
    'hosting.pull.get': onRepo(m['hosting.pull.get'], async (s, p, ctx) => {
      const r = await services.pullRequests.get(s, p.number, {
        ...ctx.options,
        ...(p.remote === undefined ? {} : { remote: p.remote }),
      });
      return r.ok ? ok({ pullRequest: hostingDto.pullRequest(r.value) }) : r;
    }),
    'hosting.pull.forBranch': onRepo(m['hosting.pull.forBranch'], async (s, p, ctx) => {
      const r = await services.pullRequests.forBranch(s, p.branch, ctx.options);
      if (!r.ok) return r;
      return ok({ pullRequest: r.value === undefined ? null : hostingDto.pullRequest(r.value) });
    }),
    'hosting.pull.templates': onRepo(m['hosting.pull.templates'], async (s, _p, ctx) => {
      const r = await services.pullRequests.templates(s, ctx.options);
      return r.ok ? ok({ templates: r.value.map((t) => ({ name: t.name, body: t.body })) }) : r;
    }),
    'hosting.pull.create': onRepo(m['hosting.pull.create'], async (s, p, ctx) => {
      const r = await services.pullRequests.create(
        s,
        strip({
          title: p.title,
          body: p.body,
          template: p.template,
          branch: p.branch,
          headRemote: p.headRemote,
          base: p.base,
          draft: p.draft,
          reviewers: p.reviewers,
          assignees: p.assignees,
          labels: p.labels,
          remote: p.remote,
        }),
        ctx.options,
      );
      return r.ok ? ok({ pullRequest: hostingDto.pullRequest(r.value) }) : r;
    }),
    'hosting.pull.merge': onRepo(m['hosting.pull.merge'], async (s, p, ctx) => {
      const r = await services.pullRequests.merge(
        s,
        p.number,
        strip({
          method: p.method,
          expectedHeadSha: p.expectedHeadSha?.toLowerCase(),
          title: p.title,
          message: p.message,
          deleteBranch: p.deleteBranch,
        }),
        ctx.options,
      );
      return r.ok ? ok({ merged: r.value.merged, sha: r.value.sha }) : r;
    }),
    'hosting.pull.review': onRepo(m['hosting.pull.review'], async (s, p, ctx) => {
      const r = await services.pullRequests.review(
        s,
        p.number,
        {
          event: p.event,
          body: p.body,
          comments: p.comments.map((c) =>
            strip({
              path: c.path,
              line: c.line,
              side: c.side,
              body: c.body,
              suggestion: c.suggestion,
            }),
          ),
        },
        ctx.options,
      );
      return r.ok ? ok({ id: r.value.id, state: r.value.state, webUrl: r.value.webUrl }) : r;
    }),
    'hosting.pull.diff': onRepo(m['hosting.pull.diff'], async (s, p, ctx) => {
      const r = await services.pullRequests.diff(s, p.number, ctx.options);
      return r.ok ? ok(hostingDto.diff(r.value)) : r;
    }),
    'hosting.pull.checkout': onRepo(m['hosting.pull.checkout'], async (s, p, ctx) => {
      const r = await services.pullRequests.checkout(
        s,
        p.number,
        strip({
          mode: p.mode,
          worktreePath: p.worktreePath,
          branchName: p.branchName,
          policy: p.policy,
          remote: p.remote,
        }),
        runOptions(ctx),
      );
      if (!r.ok) return r;
      return ok({
        opId: ctx.correlationId,
        journalEntryIds: [...r.value.journalEntryIds],
        checkout: hostingDto.checkout(r.value),
      });
    }),

    // --- CI and decorations --------------------------------------------------------------
    'hosting.ci.status': onRepo(m['hosting.ci.status'], async (s, p, ctx) => {
      const host = await services.matcher.primary(s, p.remote, ctx.options);
      if (!host.ok) return host;
      const r = await host.value.provider.ciStatus(host.value.repo, p.ref, ctx.options);
      return r.ok ? ok({ status: hostingDto.ciStatus(r.value) }) : r;
    }),
    'hosting.decorations.refresh': onRepo(m['hosting.decorations.refresh'], async (s, _p, ctx) => {
      // Errors keep the previous snapshot (the service logs them): the answer is the snapshot.
      await services.refreshDecorations(s, ctx.options);
      return ok(hostingDto.decorations(services.decorationsFor(s).snapshot));
    }),
    'hosting.decorations.get': onRepo(m['hosting.decorations.get'], (s) =>
      Promise.resolve(ok(hostingDto.decorations(services.decorationsFor(s).snapshot))),
    ),

    // --- tracker and issues --------------------------------------------------------------
    'hosting.tracker.get': defineMethod(m['hosting.tracker.get'], async (ctx, p) => {
      const r = await services.trackers.get(p.repoId, ctx.options);
      return r.ok
        ? ok({ config: hostingDto.trackerConfig(r.value.config), source: r.value.source })
        : r;
    }),
    'hosting.tracker.set': defineMethod(m['hosting.tracker.set'], async (ctx, p) => {
      const c = p.config;
      const r = await services.trackers.set(
        p.repoId === undefined ? 'all' : { repoId: p.repoId },
        c.kind === 'remote' ? strip({ kind: 'remote' as const, remote: c.remote }) : c,
        ctx.options,
      );
      return r.ok ? ok(null) : r;
    }),
    'hosting.tracker.clear': defineMethod(m['hosting.tracker.clear'], async (ctx, p) => {
      const r = await services.trackers.clear(p.repoId, ctx.options);
      return r.ok ? ok(null) : r;
    }),
    'hosting.issue.list': onRepo(m['hosting.issue.list'], async (s, p, ctx) => {
      const r = await services.issues.list(
        s,
        strip({
          state: p.state,
          assignee: p.assignee,
          author: p.author,
          labels: p.labels,
          search: p.search,
          cursor: p.cursor,
          perPage: p.perPage,
        }),
        ctx.options,
      );
      return r.ok
        ? ok({ items: r.value.items.map(hostingDto.issue), nextCursor: r.value.nextCursor })
        : r;
    }),
    'hosting.issue.get': onRepo(m['hosting.issue.get'], async (s, p, ctx) => {
      const r = await services.issues.get(s, p.number, ctx.options);
      return r.ok ? ok({ issue: hostingDto.issue(r.value) }) : r;
    }),
    'hosting.issue.create': onRepo(m['hosting.issue.create'], async (s, p, ctx) => {
      const r = await services.issues.create(
        s,
        strip({ title: p.title, body: p.body, labels: p.labels, assignees: p.assignees }),
        ctx.options,
      );
      return r.ok ? ok({ issue: hostingDto.issue(r.value) }) : r;
    }),
    'hosting.issue.update': onRepo(m['hosting.issue.update'], async (s, p, ctx) => {
      const r = await services.issues.update(
        s,
        p.number,
        strip({
          title: p.title,
          body: p.body,
          state: p.state,
          labels: p.labels,
          assignees: p.assignees,
        }),
        ctx.options,
      );
      return r.ok ? ok({ issue: hostingDto.issue(r.value) }) : r;
    }),
    'hosting.issue.branchName': onRepo(m['hosting.issue.branchName'], async (s, p, ctx) => {
      const issue = await services.issues.get(s, p.number, ctx.options);
      if (!issue.ok) return issue;
      const t = await trackerOf(s, ctx);
      if (!t.ok) return t;
      const name = services.branchFromIssue.name(
        strip({
          issue: issue.value,
          repo: t.value.repo,
          providerId: t.value.providerId,
          login: t.value.login,
          template: p.template,
          maxLength: p.maxLength,
          lowercase: p.lowercase,
          separator: p.separator,
        }),
      );
      return name.ok ? ok({ name: name.value }) : name;
    }),
    'hosting.issue.createBranch': onRepo(m['hosting.issue.createBranch'], async (s, p, ctx) => {
      const issue = await services.issues.get(s, p.number, ctx.options);
      if (!issue.ok) return issue;
      const t = await trackerOf(s, ctx);
      if (!t.ok) return t;
      const r = await services.branchFromIssue.create(
        s,
        strip({
          issue: issue.value,
          repo: t.value.repo,
          providerId: t.value.providerId,
          login: t.value.login,
          name: p.name,
          startPoint: p.startPoint,
          checkout: p.checkout,
          template: p.template,
          maxLength: p.maxLength,
          lowercase: p.lowercase,
          separator: p.separator,
        }),
        runOptions(ctx),
      );
      if (!r.ok) return r;
      return ok({
        ...hostingDto.branchCreated(r.value),
        branch: r.value.branch,
        linked: r.value.linked,
        issue: hostingDto.issue(issue.value),
      });
    }),
  };

  const start = (sink: EventSink): Release => bridgeEvents(services, sink);

  return { name: 'hosting', methods, events: hostingSchemas.events, start };
}

/**
 * Forwards the account, OAuth and circuit-breaker events to `sink` (to every connection: they
 * concern the user's accounts, not one repository). Payloads are mapped through the DTOs, so
 * URLs are redacted.
 */
export function bridgeEvents(
  services: Pick<HostingApiServices, 'accounts' | 'oauth' | 'registry'>,
  sink: EventSink,
): Release {
  const releases: Release[] = [
    services.oauth.events.on('oauth.started', (e) => {
      sink.emit('oauth.started', { info: hostingDto.flowInfo(e.info) });
    }),
    services.oauth.events.on('oauth.completed', (e) => {
      sink.emit('oauth.completed', { flowId: e.flowId, accountId: e.accountId });
    }),
    services.oauth.events.on('oauth.failed', (e) => {
      sink.emit('oauth.failed', {
        flowId: e.flowId,
        code: e.code,
        ...(e.reason === undefined ? {} : { reason: e.reason }),
      });
    }),
    services.accounts.events.on('account.connected', (e) => {
      sink.emit('account.connected', { account: hostingDto.account(e.account) });
    }),
    services.accounts.events.on('account.updated', (e) => {
      sink.emit('account.updated', { account: hostingDto.account(e.account) });
    }),
    services.accounts.events.on('account.disconnected', (e) => {
      sink.emit('account.disconnected', { id: e.id, providerId: e.providerId, host: e.host });
    }),
    services.registry.events.on('circuit.opened', (e) => {
      sink.emit('circuit.opened', { name: e.name, retryAt: e.retryAt, reason: e.reason });
    }),
    services.registry.events.on('circuit.halfOpened', (e) => {
      sink.emit('circuit.halfOpened', { name: e.name });
    }),
    services.registry.events.on('circuit.closed', (e) => {
      sink.emit('circuit.closed', { name: e.name });
    }),
  ];
  return {
    release: () => {
      for (const r of releases) r.release();
    },
  };
}
