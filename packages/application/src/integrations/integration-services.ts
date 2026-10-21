/**
 * `createIntegrationServices`: the registry, accounts, OAuth, remote matching, pull requests,
 * issues, branch-from-issue, trackers and decorations wired together for the host and the
 * `api-hosting` method group (M-40).
 */
import { ok, type CallOptions, type Logger } from '@git-averse/kernel';
import type { ClockPort, DocumentStorePort, HttpClientPort } from '@git-averse/ports';

import type { RunOptions } from '../commands/index.js';
import type { BranchService, WorktreeService } from '../local/index.js';
import type { CredentialStorePort, FetchService, RemoteService } from '../remote/index.js';
import type { RepositorySession } from '../session/index.js';

import { AccountService } from './accounts.js';
import { BranchFromIssue } from './branch-from-issue.js';
import type { CircuitBreakerOptions } from './circuit-breaker.js';
import { PrDecorationLoader, PrDecorationProvider } from './decorations.js';
import { IssueService } from './issues.js';
import { OAuthService, type OAuthClientSource } from './oauth.js';
import type { LoopbackListenerPort, ProviderFactory, SecureRandomPort } from './ports.js';
import { PullRequestService, type PullRequestRefFetcher } from './pull-requests.js';
import { ProviderRegistry } from './registry.js';
import { RemoteMatcher } from './remote-matcher.js';
import { DefaultTrackerService } from './trackers.js';

/** Dependencies of {@link createIntegrationServices}. */
export interface IntegrationServicesDeps {
  readonly http: HttpClientPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly store: DocumentStorePort;
  /** Token storage (the host's secure store, refusing plaintext backends). */
  readonly tokens: CredentialStorePort;
  readonly random: SecureRandomPort;
  /** OAuth applications per provider and host; absent: token (PAT) sign-in only. */
  readonly oauthClients?: OAuthClientSource;
  readonly loopback?: LoopbackListenerPort;
  /** Remote facades of M-27 (`createRemoteServices(...).remotes` / `.fetch`). */
  readonly remotes: Pick<RemoteService, 'list' | 'add' | 'remove'>;
  readonly fetch: Pick<FetchService, 'fetch'>;
  /** Local facades of M-20 (`createLocalServices(...).branches` / `.worktrees`). */
  readonly branches: Pick<BranchService, 'create' | 'checkout' | 'setUpstream'>;
  readonly worktrees: Pick<WorktreeService, 'add'>;
  readonly refFetcher?: PullRequestRefFetcher;
  /** Factories registered at start (more can be registered on `registry` later). */
  readonly providers?: readonly ProviderFactory[];
  readonly breaker?: CircuitBreakerOptions;
  readonly oauthTimeoutMs?: number;
}

/** Every integration service. */
export interface IntegrationServices {
  readonly registry: ProviderRegistry;
  readonly accounts: AccountService;
  readonly oauth: OAuthService;
  readonly matcher: RemoteMatcher;
  readonly pullRequests: PullRequestService;
  readonly issues: IssueService;
  readonly branchFromIssue: BranchFromIssue;
  readonly trackers: DefaultTrackerService;
  readonly decorationLoader: PrDecorationLoader;
  /** A decoration provider per repository session (created on first use). */
  decorationsFor(session: Pick<RepositorySession, 'id'>): PrDecorationProvider;
  /** Reloads the decorations of `session` from the provider. Errors keep the old snapshot. */
  refreshDecorations(session: RepositorySession, o?: CallOptions): Promise<void>;
  /** Drops a session's decoration provider (repository closed). */
  forgetDecorations(session: Pick<RepositorySession, 'id'>): void;
  /** Cancels OAuth flows, clears caches and listeners. Idempotent. */
  dispose(): void;
}

/** Builds the integration services. */
export function createIntegrationServices(deps: IntegrationServicesDeps): IntegrationServices {
  // The registry asks the account service for tokens and the account service verifies new
  // tokens through the registry: the closure breaks the construction cycle.
  const late: { accounts?: AccountService } = {};
  const registry = new ProviderRegistry({
    http: deps.http,
    clock: deps.clock,
    logger: deps.logger,
    token: (account, o) => late.accounts?.token(account, o) ?? Promise.resolve(ok(null)),
    ...(deps.breaker === undefined ? {} : { breaker: deps.breaker }),
  });
  for (const f of deps.providers ?? []) registry.register(f);
  const accounts = new AccountService({
    store: deps.store,
    tokens: deps.tokens,
    registry,
    clock: deps.clock,
    logger: deps.logger,
  });
  late.accounts = accounts;
  const oauth = new OAuthService({
    http: deps.http,
    clock: deps.clock,
    logger: deps.logger,
    random: deps.random,
    registry,
    accounts,
    clients: deps.oauthClients ?? (() => undefined),
    ...(deps.loopback === undefined ? {} : { loopback: deps.loopback }),
    ...(deps.oauthTimeoutMs === undefined ? {} : { timeoutMs: deps.oauthTimeoutMs }),
  });
  accounts.useRefresher((account, refreshToken, o) => oauth.refresh(account, refreshToken, o));
  const matcher = new RemoteMatcher({ registry, accounts, remotes: deps.remotes });
  const trackers = new DefaultTrackerService({ store: deps.store });
  const pullRequests = new PullRequestService({
    matcher,
    remotes: deps.remotes,
    fetch: deps.fetch,
    branches: deps.branches,
    worktrees: deps.worktrees,
    ...(deps.refFetcher === undefined ? {} : { refFetcher: deps.refFetcher }),
  });
  const issues = new IssueService({ registry, matcher, accounts, trackers });
  const branchFromIssue = new BranchFromIssue({
    branches: {
      create: (session, name, opts, o?: RunOptions) => deps.branches.create(session, name, opts, o),
      checkout: (session, target, opts, o?: RunOptions) =>
        deps.branches.checkout(session, target, opts, o),
    },
    trackers,
  });
  const decorationLoader = new PrDecorationLoader({ matcher, trackers });
  const decorations = new Map<string, PrDecorationProvider>();
  const decorationsFor = (session: Pick<RepositorySession, 'id'>): PrDecorationProvider => {
    let d = decorations.get(session.id);
    if (d === undefined) {
      d = new PrDecorationProvider();
      decorations.set(session.id, d);
    }
    return d;
  };
  let disposed = false;
  return {
    registry,
    accounts,
    oauth,
    matcher,
    pullRequests,
    issues,
    branchFromIssue,
    trackers,
    decorationLoader,
    decorationsFor,
    refreshDecorations: async (session, o) => {
      const snap = await decorationLoader.load(session, o);
      if (!snap.ok) {
        deps.logger.debug('decorations not refreshed', { code: snap.error.code });
        return;
      }
      if (!disposed) decorationsFor(session).update(snap.value);
    },
    forgetDecorations: (session) => {
      decorations.get(session.id)?.events.clear();
      decorations.delete(session.id);
    },
    dispose: () => {
      if (disposed) return;
      disposed = true;
      oauth.dispose();
      for (const d of decorations.values()) d.events.clear();
      decorations.clear();
      accounts.events.clear();
      oauth.events.clear();
      registry.dispose();
    },
  };
}
