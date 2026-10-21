/**
 * Integration core (module M-33, milestone 0.5): hosting provider plug-ins and their consumers.
 * `ProviderRegistry` (plug-in registry + factory), `AccountService` (several accounts per
 * provider, matched to remotes by host and owner), `RemoteMatcher`, `OAuthService` (PKCE
 * loopback and device flow), `PullRequestService` (list/create/checkout incl. worktree, merge,
 * review, diff), `IssueService`, `BranchFromIssue` (naming templates), `DefaultTrackerService`,
 * `PrDecorationProvider` (PR/CI/issue badges through the `DecorationProvider` plug-in point),
 * tokens in a `CredentialStorePort`, and a per-host `CircuitBreaker`. Features F-104–F-106,
 * F-111–F-116, F-119, F-123–F-125.
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-33), kept minimal:
 *
 * 1. Ports. `@git-averse/ports` has no hosting, loopback or random ports, and this module may
 *    only touch its own directory. `HostingProviderPort`, `ProviderFactory`, `ProviderContext`,
 *    `LoopbackListenerPort`, `SecureRandomPort` and the `Hosted*` records are declared in
 *    `ports.ts`, which imports only kernel and ports so the lead can move it verbatim into
 *    `@git-averse/ports` — the hosting adapters (M-34..M-39) may not import `application`.
 *    `hosting-provider.contract.ts` (the shared provider contract suite) likewise imports only
 *    vitest, kernel and `ports.ts`, ready for `@git-averse/ports/contracts`.
 *    `CredentialStorePort` is M-27's consumer-side declaration (`../remote`).
 * 2. `HostingProviderPort` additions: `currentUser` (verifying a token and learning the login
 *    is impossible otherwise), `repo` (default branch for new PRs); `forks` is an object with
 *    `list` and `create` (F-102 needs both). Records are prefixed `Hosted*` and services avoid
 *    the names M-27 exports (`PullRequest` there is a git pull), so the barrel has no clashes.
 * 3. `ProviderRegistry.register` throws on a duplicate id (a wiring defect, the sketch returns
 *    `Release`); `for(remoteUrl, accounts)` is backed by `resolve`, which also returns the
 *    matched account and repository; anonymous connections serve public data on SaaS hosts
 *    (F-102 "Free (public)"). Every connection is wrapped by the host's `CircuitBreaker`
 *    (`withCircuitBreaker`); rate limits (`Io`, `details.reason: 'rateLimited'`) open it at
 *    once until `retryAfterMs`.
 * 4. Tokens are stored through `CredentialStorePort` as `https://<login>@<host>/` with the
 *    OAuth refresh token and expiry in `oauthRefreshToken`/`passwordExpiryUtc`; account records
 *    (no secrets) are a versioned document (`integrations/accounts`). The host must pass a
 *    secure store (safeStorage), not a plaintext helper.
 * 5. OAuth: the client id (and, where a provider insists, a secret) comes from the host's
 *    `OAuthClientSource`; endpoints come from `ProviderFactory.oauth`. `start()` returns an
 *    `OAuthFlow` (`info` for the UI, `result`, `cancel`) and emits `oauth.*` events.
 *    PKCE and `state` use `SecureRandomPort`; SHA-256 is a local pure-TypeScript copy.
 *    Redirect requests with a wrong `state` are answered and ignored (up to 5), never trusted.
 * 6. `PullRequestService.checkout` drives M-27's `RemoteService.add`/`FetchService.fetch` and
 *    M-20's `BranchService.checkout`/`WorktreeService.add` (all journaled, undoable). A fork's
 *    remote is added only when no remote points at the fork, and removed again when a later
 *    step fails. A deleted fork falls back to the provider's `checkoutRef`
 *    (`refs/pull/N/head`) through the optional `PullRequestRefFetcher` — `FetchService` has no
 *    refspec parameter; `remotePortRefFetcher` adapts M-25's `RemotePort.fetch` (without the
 *    credential prompt bridge, so only for remotes that need no prompt). M-20's
 *    `branch.checkout`/`worktree.add` start a new branch from the resolved commit and so never
 *    set its upstream: the service sets it with `BranchService.setUpstream` (a third journal
 *    entry; `tracking: false` in the result when that fails). Fork branches are named
 *    `owner-branch` (`owner/branch` would be ambiguous with `refs/remotes/owner/branch`), then
 *    `pr/<n>` when that is taken. The server's head branch name is validated before use.
 * 7. `PrDecorationProvider` is a per-repository snapshot (`update`), since
 *    `DecorationProvider.decorationsFor` is synchronous; `PrDecorationLoader` builds the
 *    snapshot (open + recently merged PRs, CI for up to 20 heads, issue links), best effort
 *    beyond the open-PR list.
 * 8. `DefaultTrackerService` also stores the branch → issue links of `BranchFromIssue`
 *    (F-124's tracker icon) in the same document (`integrations/trackers`).
 */
export * from './ports.js';
export {
  parseRemoteUrl,
  genericRepoId,
  repoIdOfRemote,
  sameRepo,
  repoFullName,
  type ParsedRemoteUrl,
} from './remote-url.js';
export {
  CircuitBreaker,
  isCircuitOpen,
  isTransientFailure,
  withCircuitBreaker,
  type CircuitBreakerOptions,
  type CircuitEvents,
  type CircuitState,
} from './circuit-breaker.js';
export {
  ProviderRegistry,
  matchAccount,
  type HostingAccount,
  type ProviderRegistryDeps,
  type ProviderRegistryEvents,
  type ProviderResolution,
} from './registry.js';
export {
  AccountService,
  accountId,
  accountsDocumentName,
  tokenUrl,
  type AccountEvents,
  type AccountPatch,
  type AccountServiceDeps,
  type ConnectAccountRequest,
  type OAuthTokenSet,
  type TokenRefresher,
} from './accounts.js';
export { RemoteMatcher, type HostedRemote, type RemoteMatcherDeps } from './remote-matcher.js';
export {
  OAuthService,
  createPkce,
  pkceChallenge,
  safeEqual,
  withQuery,
  type OAuthClient,
  type OAuthClientSource,
  type OAuthEvents,
  type OAuthFlow,
  type OAuthFlowInfo,
  type OAuthFlowKind,
  type OAuthServiceDeps,
  type OAuthStartRequest,
  type PkcePair,
} from './oauth.js';
export {
  DefaultTrackerService,
  maxIssueLinksPerRepo,
  trackersDocumentName,
  type IssueLink,
  type IssueTrackerConfig,
  type IssueTrackerSource,
} from './trackers.js';
export {
  IssueService,
  type IssueCreateRequest,
  type IssueListQuery,
  type IssueServiceDeps,
  type IssueTracker,
} from './issues.js';
export {
  BranchFromIssue,
  defaultBranchTemplate,
  issueBranchType,
  renderBranchName,
  type BranchFromIssueDeps,
  type BranchFromIssueRequest,
  type BranchFromIssueResult,
  type BranchNameContext,
  type BranchNameOptions,
} from './branch-from-issue.js';
export {
  PullRequestService,
  defaultWorktreePath,
  forkRemoteName,
  type PullRequestCheckoutOptions,
  type PullRequestCheckoutResult,
  type PullRequestCreateRequest,
  type PullRequestFilter,
  type PullRequestListQuery,
  type PullRequestRefFetcher,
  type PullRequestServiceDeps,
} from './pull-requests.js';
export { remotePortRefFetcher } from './ref-fetcher.js';
export {
  PrDecorationLoader,
  PrDecorationProvider,
  type PrBranchEntry,
  type PrDecorationEvents,
  type PrDecorationLoaderDeps,
  type PrDecorationSnapshot,
} from './decorations.js';
export {
  createIntegrationServices,
  type IntegrationServices,
  type IntegrationServicesDeps,
} from './integration-services.js';
